import Sumeragi.CompiledEnterProgram
import Sumeragi.CompiledResumeProgram
import Sumeragi.CompiledWindow
import Sumeragi.CommitteeHandoff

/-! Height entry in the retained reducer, on normal returns of the named leaves.
The initial observation ends immediately before taking the restore record.
The later receiver calculation uses the actual branch selected for that record. -/
namespace Sumeragi.CompiledEnter

open AppliedNotice
open TipWindow (sat)

/-- Values read at the initial observation cut. Missing fields expose a missing MIR write. -/
structure Initial where
  awaiting : Bool := true
  height : Option UInt64 := none
  view : Option UInt64 := none
  config : Option Config := none

private def initialWrite (t : UInt64) (c : Config) (s : Initial) : Op → Initial
  | .write "awaiting" "false" => {s with awaiting := false}
  | .write "awaiting" "true" => {s with awaiting := true}
  | .write "height" "target" => {s with height := some t}
  | .write "view" "0" => {s with view := some 0}
  | .write "cfg" "config" => {s with config := some c}
  | _ => s

/-- Stop at the call, before a restore can reinstate a lock or change the view. -/
def initial (target : UInt64) (cfg : Config) (same topo halted record : Bool) : Initial :=
  ((entryOps same topo halted record).takeWhile (· != Op.call "take_restore")).foldl
    (initialWrite target cfg) {}

/-- All topology, halt and restore cases have the same initial observation. -/
theorem initial_eq (t : UInt64) (c : Config) (same topo halted record : Bool) :
    initial t c same topo halted record = ⟨false, some t, some 0, some c⟩ := by
  cases same <;> cases topo <;> cases halted <;> cases record <;> rfl

/-- The debug-profile certificate-cache capacity multiplication must fit in usize. -/
def Capacity (c : Config) : Prop := 4 * c.committee.length < 2^64

instance (c : Config) : Decidable (Capacity c) := inferInstanceAs (Decidable (_ < _))

/-- The abstract slot denotes the lookup on this Core. A failed arithmetic
check has no normal observation. The four branch bits can be fixed at the
initial cut by `initial_eq`. Normal returns of earlier leaf calls are implicit. -/
def outcome (a g t : UInt64) (slot : Option Slot) : Option HeightResume.Action :=
  match gate a g t slot, slot with
  | .wait, _ => some .wait
  | .admitted, some (.ready c) =>
    if Capacity c then
      let s := initial t c false false false false
      match s.awaiting, s.height, s.view, s.config with
      | false, some h, some v, some cfg => some (.enter h v cfg)
      | _, _, _, _ => none
    else none
  | _, _ => none

theorem contains_eq (e : Epoch) (t : UInt64) : contains e t = e.contains t := by
  by_cases h : e.first ≤ t <;> by_cases k : t ≤ e.last <;>
    simp [contains, Epoch.contains,h,k]

/-- The ready-slot observation agrees with HeightResume.enter whenever the
debug bound and checked allocation count fit. This includes every late call
satisfying those bounds, irrespective of subsequent key/restore decisions. -/
theorem outcome_eq (a g t : UInt64) (c : Config)
    (bound : t ≤ sat a 2) (fits : Capacity c) :
    outcome a g t (some (.ready c)) = some (HeightResume.enter a g t (some (.ready c))) := by
  by_cases cover : c.epoch.contains t = true <;> by_cases afterG : g < c.epoch.first <;>
    by_cases behind : a.toNat < c.epoch.first.toNat - 1 <;>
    simp [outcome,gate,contains_eq,cover,afterG,behind,bound,fits,initial_eq,HeightResume.enter]

theorem debug_failure (a g t : UInt64) (c : Config) (covered : c.epoch.contains t = true)
    (parent : g < c.epoch.first → ¬ a.toNat < c.epoch.first.toNat - 1)
    (outside : ¬ t ≤ sat a 2) : outcome a g t (some (.ready c)) = none := by
  by_cases h : g < c.epoch.first
  · simp [outcome,gate,contains_eq,covered,h,parent h,outside]
  · simp [outcome,gate,contains_eq,covered,h,outside]

/-- Lift the actual call interpretation to an optional normal result. -/
def observe (s : State) (g height : UInt64) (awaiting : Bool) : Option HeightResume.Result :=
  let what := CompiledResume.dispatch s.applied s.tip.height height awaiting s.slots
  let observed : Option HeightResume.Action := match what with
    | .enter t _ => outcome s.applied g t (s.slots t)
    | .wait => some .wait
    | .idle => some .idle
    | .maybeExecute => some .maybeExecute
  observed.map fun act => ⟨CompiledResume.anchor s.applied s.tip.height, act⟩

theorem observe_eq (s : State) (g h : UInt64) (awaiting : Bool)
    (bound : sat s.tip.height 1 ≤ sat s.applied 2)
    (size : ∀ c, s.slots (sat s.tip.height 1) = some (.ready c) → Capacity c) :
    observe s g h awaiting = some (HeightResume.resume s g h awaiting) := by
  cases awaiting with
  | false =>
    by_cases active : sat s.applied 1 = h <;>
      simp [observe,CompiledResume.dispatch,CompiledResume.anchor,HeightResume.resume,active]
  | true =>
    cases found : s.slots (sat s.tip.height 1) with
    | none => simp [observe,CompiledResume.dispatch,CompiledResume.anchor,HeightResume.resume,HeightResume.enter,found]
    | some slot =>
      cases slot with
      | pending => simp [observe,CompiledResume.dispatch,CompiledResume.anchor,HeightResume.resume,HeightResume.enter,found]
      | ready c =>
        simp [observe,CompiledResume.dispatch,CompiledResume.anchor,HeightResume.resume,found,
          outcome_eq _ _ _ _ bound (size c found)]

/-- Existing apply-window consumption, followed by the compiled entry at its
caller. Rejection and failure to return both yield no observation. -/
def callback (hd : Headers) (s : State) (e : AppliedNotice.Event)
    (g h : UInt64) (awaiting : Bool) :=
  (CompiledWindow.applyNotice s hd e).bind fun p => observe p.1 g h awaiting

theorem callback_eq (hd : Headers) (s : State) (e : AppliedNotice.Event)
    (g h : UInt64) (awaiting : Bool)
    (size : ∀ xs, consume hd CompiledValidateHeight.valid s e = some xs → ∀ c,
      (publish s e (some xs)).slots (sat s.tip.height 1) = some (.ready c) → Capacity c) :
    callback hd s e g h awaiting = HeightResume.callback hd CompiledValidateHeight.valid s e g h awaiting := by
  rw [callback, CompiledWindow.consume_eq, HeightResume.callback]
  cases accepted : consume hd CompiledValidateHeight.valid s e with
  | none => rfl
  | some xs =>
    exact observe_eq _ _ _ _ (HeightResume.targetBounds accepted).2 (size xs accepted)

end Sumeragi.CompiledEnter

namespace Sumeragi.CompiledEnter
open AppliedNotice

abbrev Candidate := Nat × Nat × UInt64 × Bool

/-- Enumerate the matching positions before testing anchoring or the abstention floor. -/
def candidates (committee : List Nat) : List (Nat × UInt64 × Bool) → Nat → List Candidate
  | [], _ => []
  | (pk, below, anchored) :: tail, slot =>
    ((committee.idxOf? pk).map fun index => (slot, index, below, anchored)).toList ++
      candidates committee tail (slot + 1)

def classify (height : UInt64) : List Candidate → Choice
  | [] => .observer
  | [(slot, index, below, anchored)] =>
    if anchored && height ≥ below then .key slot index else .observer
  | _ :: _ :: _ => .conflict

theorem signerLoop_eq (cs : List Nat) (h : UInt64) (ks : List (Nat × UInt64 × Bool))
    (i : Nat) (saved : Option Candidate) :
    signerLoop cs h ks i saved = classify h (saved.toList ++ candidates cs ks i) := by
  induction ks generalizing i saved with
  | nil =>
    cases saved with
    | none => rfl
    | some v =>
      rcases v with ⟨s,m,b,a⟩
      cases a <;> simp [signerLoop,candidates,classify]
  | cons k tail ih =>
    rcases k with ⟨pk,b,a⟩
    cases saved with
    | none =>
      cases lookup : cs.idxOf? pk <;> simp [signerLoop,candidates,lookup,ih]
    | some v =>
      rcases v with ⟨s,m,f,x⟩
      cases lookup : cs.idxOf? pk <;> simp [signerLoop,candidates,lookup,ih,classify]

theorem choose_eq (ks : List (Nat × UInt64 × Bool)) (cs : List Nat) (h : UInt64) :
    choose ks cs h = classify h (candidates cs ks 0) := signerLoop_eq cs h ks 0 none

/-- If pruning leaves no record at this height, no key can halt or restore,
including retired keys and a key identified by an out-of-range slot. -/
theorem no_restore (ks : List Key) (me : Option Me) (a : Bool) (h : UInt64)
    (checkTip : Record → Bool) (noDue : dueRecords (pruneKeys ks h) h = []) :
    takeRestore ks me a h checkTip = (pruneKeys ks h, false, none) := by
  simp only [takeRestore,noDue,List.all_nil,if_true]
  split
  · rfl
  next m he =>
    split
    · rfl
    next k present =>
      cases got : k.restore.filter (fun r => r.height == h) with
      | none => rfl
      | some r =>
        have x : r ∈ dueRecords (pruneKeys ks h) h :=
          List.mem_filterMap.mpr ⟨k, List.mem_of_getElem? present, got⟩
        simp [noDue] at x

/-- The per-node keys and probe map, plus its lookup window and quorum check. -/
structure Probe where
  rawKeys : List Key
  entries : List (Nat × UInt64)
  window : Window
  epoch : Option EpochId
  anchored : List Nat → (Nat → Bool) → List (Nat × UInt64) → UInt64 → Bool

/-- The observations of named leaves belong to this invocation. Both hint
values and the new proxy function are topology projections. The record
check is the native authenticity interface. -/
structure Inputs where
  prior : ReceivedQuorum.Receiver
  context : VotePreimage.Hash32
  probe : Probe
  matchesTip : Record → Bool
  sameParent : Bool
  hasTopology : Bool
  currentHint : UInt8
  reconstructedHint : UInt8
  newProxy : UInt64 → Nat

def Inputs.keys (i : Inputs) : List Key :=
  let t := i.prior.tip
  let cfg := match i.probe.window (TipWindow.sat t 2) with
    | some (.ready c) => some c
    | _ => none
  (pruneProbe i.probe.rawKeys i.probe.entries t cfg i.probe.epoch i.probe.anchored).1

def selected (i : Inputs) (c : Config) (t : UInt64) := selectKeys choose i.keys c.committee t

def taken (i : Inputs) (c : Config) (t : UInt64) :=
  takeRestore i.keys (selected i c t).1 false t i.matchesTip

def stageHint (i : Inputs) := if i.sameParent then i.currentHint else i.reconstructedHint

/-- Project reset_view's MIR assignments onto the receiver stage. -/
private def resetStage (hint : UInt8) (before : UInt8) :=
  resetOps.foldl (fun stage op => match op with
    | .write "stage" "core.hint" => hint
    | _ => stage) before

/-- Execute the receiver-relevant assignments and key selection in MIR order.
The state in front of the final restore/propose call is the input to that call. -/
private def receiverWrite (i : Inputs) (c : Config) (t : UInt64)
    (s : UInt8 × ReceivedQuorum.Receiver) (op : Op) : UInt8 × ReceivedQuorum.Receiver :=
  let r := s.2
  let next := match op with
    | .write "awaiting" "false" => {r with awaiting := false}
    | .write "height" "target" => {r with core := {r.core with height := t}}
    | .write "view" "0" => {r with core := {r.core with view := 0}}
    | .call "reset_view" => {r with stage := resetStage s.1 r.stage}
    | .call "clear_answered" => {r with core := {r.core with answered := fun _ _ => false}}
    | .write "votes" "emptyPools" => {r with core := {r.core with votes := VotePool.empty}}
    | .write "high_pqc" "none" => {r with core := {r.core with high := none}}
    | .write "cfg" "config" =>
      {r with config := {r.config with epoch := CommitteeHandoff.epochBytes c.epoch.id i.context,
                                       committee := c.committee}}
    | .write "topo" "newTopo" => {r with core := {r.core with proxy := i.newProxy}}
    | .call "select_keys" => {r with core := {r.core with myIndex := (selected i c t).1.map Me.index}}
    | .call "take_restore" => {r with halted := r.halted || (taken i c t).2.1}
    | _ => r
  let hint := match op with
    | .write "hint" "currentHint" => i.currentHint
    | .write "hint" "reconstructedHint" => i.reconstructedHint
    | _ => s.1
  (hint,next)

def steps (i : Inputs) (c : Config) (t : UInt64) :=
  entryOps i.sameParent i.hasTopology (i.prior.halted || (taken i c t).2.1) (taken i c t).2.2.isSome

def beforeTail (i : Inputs) (c : Config) (t : UInt64) : ReceivedQuorum.Receiver :=
  ((steps i c t).foldl (receiverWrite i c t) (0, i.prior)).2

/-- All receiver fields inherited by CommitteeHandoff.receiver that actually
change on entry are reconstructed here from the same Core and its leaves. -/
def handoffBase (i : Inputs) (c : Config) (t : UInt64) : ReceivedQuorum.Receiver :=
  {i.prior with
    stage := stageHint i
    halted := i.prior.halted || (taken i c t).2.1
    core := {i.prior.core with
      myIndex := (selected i c t).1.map Me.index
      proxy := if i.hasTopology then i.newProxy else i.prior.core.proxy
      answered := fun _ _ => false}}

theorem beforeTail_eq (i : Inputs) (c : Config) (t : UInt64) :
    beforeTail i c t = CommitteeHandoff.receiver (handoffBase i c t) i.prior.tip t 0 c i.context := by
  -- The generated lists have two common stretches. Check their partition
  -- using operations alone, then interpret each stretch once on symbolic state.
  let base := entryOps true false true false
  let front := (base.drop 1).take 18
  let back := base.drop 19
  let first (same : Bool) : List Op :=
    if same then [.write "hint" "currentHint"] else [.write "hint" "reconstructedHint"]
  let topology (has : Bool) : List Op := if has then [.write "topo" "newTopo"] else []
  let last (halted record : Bool) : List Op :=
    if halted then [] else if record then [.call "restore_round"] else [.call "propose"]
  have partition (same topo halted record : Bool) :
      entryOps same topo halted record = first same ++ front ++ topology topo ++ back ++ last halted record := by
    cases same <;> cases topo <;> cases halted <;> cases record <;> rfl
  let write := receiverWrite i c t
  have first_eq (same : Bool) : (first same).foldl write (0,i.prior) =
      ((if same then i.currentHint else i.reconstructedHint),i.prior) := by cases same <;> rfl
  let fresh (hint : UInt8) : ReceivedQuorum.Receiver :=
    {i.prior with
      awaiting := false
      stage := hint
      config := {i.prior.config with
        epoch := CommitteeHandoff.epochBytes c.epoch.id i.context
        committee := c.committee}
      core := {i.prior.core with
        height := t
        view := 0
        high := none
        votes := VotePool.empty
        answered := fun _ _ => false}}
  have front_eq (hint : UInt8) : front.foldl write (hint,i.prior) = (hint,fresh hint) := by rfl
  have topo_eq (has : Bool) (hint : UInt8) (r : ReceivedQuorum.Receiver) :
      (topology has).foldl write (hint,r) =
        (hint,{r with core := {r.core with proxy := if has then i.newProxy else r.core.proxy}}) := by
    cases has <;> rfl
  have back_eq (hint : UInt8) (r : ReceivedQuorum.Receiver) :
      back.foldl write (hint,r) = (hint,{r with
        halted := r.halted || (taken i c t).2.1
        core := {r.core with myIndex := (selected i c t).1.map Me.index}}) := by rfl
  have last_eq (halted record : Bool) (s : UInt8 × ReceivedQuorum.Receiver) :
      (last halted record).foldl write s = s := by cases halted <;> cases record <;> rfl
  unfold beforeTail steps
  rw [partition]
  change (((first i.sameParent ++ front ++ topology i.hasTopology ++ back ++
    last (i.prior.halted || (taken i c t).2.1) (taken i c t).2.2.isSome).foldl write (0,i.prior)).2) = _
  simp only [List.foldl_append,first_eq,front_eq,topo_eq,back_eq,last_eq] <;> rfl

/-- Restore is a stateful continuation. It may reinsert an own vote, form a
certificate and change height again. Its result must not be erased at return. -/
def returnReceiver (i : Inputs) (c : Config) (t : UInt64)
    (restore : Record → ReceivedQuorum.Receiver → ReceivedQuorum.Receiver) :=
  ((steps i c t).foldl (fun r op => match op with
    | .call "restore_round" => ((taken i c t).2.2.map fun record => restore record r).getD r
    | _ => r) (beforeTail i c t))

private theorem returnReceiver_eq (i : Inputs) (c : Config) (t : UInt64) (f) :
    returnReceiver i c t f =
      if i.prior.halted || (taken i c t).2.1 then beforeTail i c t
      else ((taken i c t).2.2.map fun record => f record (beforeTail i c t)).getD (beforeTail i c t) := by
  unfold returnReceiver steps
  cases i.sameParent <;> cases i.hasTopology <;> cases (i.prior.halted || (taken i c t).2.1) <;>
    cases (taken i c t).2.2 <;> rfl

/-- Includes the guard before any state change. There is no normal receiver
on the debug panic edge or on checked certificate capacity overflow. -/
def runReceiver (i : Inputs) (a g t : UInt64) (slot : Option Slot)
    (restore : Record → ReceivedQuorum.Receiver → ReceivedQuorum.Receiver) :
    Option ReceivedQuorum.Receiver :=
  match gate a g t slot, slot with
  | .wait, _ => some {i.prior with awaiting := true}
  | .admitted, some (.ready c) =>
    if Capacity c then some (returnReceiver i c t restore) else none
  | _, _ => none

theorem awaiting (i : Inputs) (a g t : UInt64) (slot : Option Slot) (restore)
    (waits : gate a g t slot = .wait) :
    runReceiver i a g t slot restore = some {i.prior with awaiting := true} := by
  simp [runReceiver,waits]

/-- All admitted returns, including a pre-existing halt, a rejected record,
or a due record that belongs to a different signing slot. -/
theorem receiver_cases (i : Inputs) (a g t : UInt64) (c : Config)
    (restore : Record → ReceivedQuorum.Receiver → ReceivedQuorum.Receiver)
    (entered : gate a g t (some (.ready c)) = .admitted) (fits : Capacity c) :
    let fresh := CommitteeHandoff.receiver (handoffBase i c t) i.prior.tip t 0 c i.context
    runReceiver i a g t (some (.ready c)) restore = some (
      if i.prior.halted || (taken i c t).2.1 then fresh
      else ((taken i c t).2.2.map fun record => restore record fresh).getD fresh) := by
  simp only [runReceiver,entered,fits,if_pos,returnReceiver_eq,beforeTail_eq]

/-- Fresh post-entry receiver, with the inherited fields projected from the
same node. `propose` at view zero can only schedule a build. -/
theorem receiver (i : Inputs) (a g t : UInt64) (c : Config) (restore)
    (entered : gate a g t (some (.ready c)) = .admitted) (fits : Capacity c)
    (noneDue : dueRecords (pruneKeys i.keys t) t = []) :
    runReceiver i a g t (some (.ready c)) restore =
      some (CommitteeHandoff.receiver (handoffBase i c t) i.prior.tip t 0 c i.context) := by
  have noR := no_restore i.keys (selected i c t).1 false t i.matchesTip noneDue
  simp [runReceiver,entered,fits,returnReceiver_eq,taken,noR,beforeTail_eq]

theorem restored (i : Inputs) (a g t : UInt64) (c : Config) (f) (r : Record) (ks : List Key)
    (entered : gate a g t (some (.ready c)) = .admitted) (fits : Capacity c)
    (live : i.prior.halted = false) (found : taken i c t = (ks,false,some r)) :
    runReceiver i a g t (some (.ready c)) f =
      some (f r (CommitteeHandoff.receiver (handoffBase i c t) i.prior.tip t 0 c i.context)) := by
  simp [runReceiver,entered,fits,returnReceiver_eq,live,found,beforeTail_eq]

theorem fresh_proposal (eligible : Bool) (atTime : UInt64) (tc : Option UInt64) (lock body : Bool) :
    proposalOps eligible 0 atTime tc lock body = if eligible then [.schedule atTime] else [] := by
  cases eligible <;> rfl

end Sumeragi.CompiledEnter

namespace Sumeragi.CompiledEnter
open AppliedNotice

/-- Entry sites where the output vector can grow. Pruning and fresh round
scheduling are silent on that vector. A restore may run other handlers. -/
inductive Site where
  | budget | keys | records | propose | restore
  deriving DecidableEq, Repr

private def emissionSite : Op → Option Site
  | .call "update_t_max" => some .budget
  | .call "select_keys" => some .keys
  | .call "take_restore" => some .records
  | .call "propose" => some .propose
  | .call "restore_round" => some .restore
  | _ => none

theorem emission_order (same topo halted record : Bool) :
    (entryOps same topo halted record).filterMap emissionSite =
      [.budget, .keys, .records] ++
        (if halted then [] else if record then [.restore] else [.propose]) := by
  cases same <;> cases topo <;> cases halted <;> cases record <;> rfl

inductive Push where
  | localFault (fault : EntryFault)
  | inconsistent
  deriving Repr, DecidableEq

private def leafPush : LeafOp → Option Push
  | .pushFault f => some (.localFault f)
  | .pushHalt => some .inconsistent
  | _ => none

theorem budget_push (effective cap required limit reported : UInt64) :
    (budgetOps effective cap required limit reported).filterMap leafPush =
      if limit < required ∧ required ≠ reported then [.localFault (.tooTight required)] else [] := by
  by_cases capChange : effective = cap <;> by_cases tight : limit < required <;>
    by_cases newReq : required = reported <;> simp [budgetOps,localFaultOps,leafPush,capChange,tight,newReq]

/-- External arithmetic results and the leader-eligibility and time read by
the fresh proposal call. The callee effects of a restored record are threaded
through in their original order. `Sum.inr` carries those opaque native actions. -/
structure Budget where
  effective : UInt64
  oldCap : UInt64
  required : UInt64
  limit : UInt64
  reported : UInt64
  eligible : Bool
  scheduledAt : UInt64

def emitted {α : Type} (i : Inputs) (c : Config) (t : UInt64) (b : Budget)
    (resumeActions : Record → ReceivedQuorum.Receiver → List α) : List (Sum Push α) :=
  ((steps i c t).filterMap emissionSite).flatMap fun site =>
    let native (ops : List LeafOp) := (ops.filterMap leafPush).map Sum.inl
    match site with
    | .budget => native (budgetOps b.effective b.oldCap b.required b.limit b.reported)
    | .keys => if (selected i c t).2.2 then native (localFaultOps (.conflict t)) else []
    | .records => if (taken i c t).2.1 then native (haltOps i.prior.halted) else []
    | .propose => native (proposalOps b.eligible 0 b.scheduledAt none false false)
    | .restore => (((taken i c t).2.2.map (fun record => resumeActions record (beforeTail i c t))).getD []).map Sum.inr

theorem emitted_eq {α : Type} (i : Inputs) (c : Config) (t : UInt64) (b : Budget)
    (f : Record → ReceivedQuorum.Receiver → List α) :
    emitted i c t b f =
      (if b.limit < b.required ∧ b.required ≠ b.reported then
        [Sum.inl (.localFault (.tooTight b.required))] else []) ++
      ((if (selected i c t).2.2 then [Sum.inl (.localFault (.conflict t))] else []) ++
      ((if (taken i c t).2.1 && !i.prior.halted then [Sum.inl .inconsistent] else []) ++
      (if i.prior.halted || (taken i c t).2.1 then [] else
        (((taken i c t).2.2.map (fun r => f r (beforeTail i c t))).getD []).map Sum.inr))) := by
  unfold emitted steps
  rw [emission_order]
  cases i.prior.halted <;> cases (taken i c t).2.1 <;> cases (taken i c t).2.2 <;>
    cases (selected i c t).2.2 <;> cases b.eligible <;>
    by_cases tight : b.limit < b.required ∧ b.required ≠ b.reported <;>
    simp [budget_push,haltOps,localFaultOps,leafPush,fresh_proposal,tight]

end Sumeragi.CompiledEnter

namespace Sumeragi.CompiledEnter
open AppliedNotice

/-- Stateful calls below restore_round. Each call returns its own receiver
and appends its own output, including any recursively committed height. -/
inductive RecoveryCall where
  | buildTimeout | recordVote | wantPrepare | wantLock | wantProposal | propose
  | poolInsert | timeoutInsert | tryCommit
  deriving DecidableEq, Repr

/-- Projected record fields and per-site replies. The caller reads each from the
selected record or the running Core. The lock id denotes the complete recorded QC. -/
structure Recovery (α : Type) where
  reads : Record → RestoreSignals
  lockId : Record → Nat
  invoke : RecoveryCall → Record → ReceivedQuorum.Receiver → ReceivedQuorum.Receiver × List α

abbrev RecoveryResult (α : Type) := ReceivedQuorum.Receiver × List (Sum Push α)

private def descendant : Op → Option RecoveryCall
  | .call "build_timeout" => some .buildTimeout
  | .call "record_vote" => some .recordVote
  | .call "want_prepare" => some .wantPrepare
  | .call "want_lock" => some .wantLock
  | .call "want_proposal" => some .wantProposal
  | .call "propose" => some .propose
  | .call "pool_insert" => some .poolInsert
  | .call "timeout_insert" => some .timeoutInsert
  | .call "try_commit" => some .tryCommit
  | _ => none

def resolved (r : RestoreSignals) := resumeView r.proposal r.prepare r.timeout r.lock r.highTc

/-- The lock/view/stage assignments affect this receiver directly. External
effects thread the receiver and append output at their own occurrence. -/
def restoreStep (env : Recovery α) (record : Record) (r : RestoreSignals) (hint : UInt8)
    (st : RecoveryResult α) (op : Op) : RecoveryResult α :=
  let rx := st.1
  match op with
  | .call "halt_inconsistent" =>
    ({rx with halted := true}, st.2 ++ ((haltOps rx.halted).filterMap leafPush).map Sum.inl)
  | .write "high_pqc" "record.lock" =>
    ({rx with core := {rx.core with high := r.lock.map fun v => ⟨v,env.lockId record⟩}}, st.2)
  | .write "view" "resumed" => ({rx with core := {rx.core with view := resolved r}}, st.2)
  | .write "stage" "core.hint" => ({rx with stage := hint},st.2)
  | .write "stage" "max(stage,1)" => ({rx with stage := max rx.stage 1},st.2)
  | _ => match descendant op with
    | none => st
    | some site =>
      let (next,added) := env.invoke site record rx
      (next,st.2 ++ added.map Sum.inr)

/-- Reuse the selected key, the post-pruning record check and the current
receiver view. The other fields are supplied by the record and named leaf calls. -/
def readRestore (i : Inputs) (c : Config) (t : UInt64) (env : Recovery α) (record : Record)
    (rx : ReceivedQuorum.Receiver) : RestoreSignals :=
  {env.reads record with
    «matches» := i.matchesTip record
    oldView := rx.core.view
    signer := ((selected i c t).1.any Me.signs && !rx.awaiting)}

def restoreRound (i : Inputs) (c : Config) (t : UInt64) (env : Recovery α) (record : Record)
    (rx : ReceivedQuorum.Receiver) : RecoveryResult α :=
  let r := readRestore i c t env record rx
  (restoreOps r).foldl (restoreStep env record r (stageHint i)) (rx,[])

/-- On a matching record with a signer, the compiled return runs the
remainder after it has installed the lock, advanced to the max of the
existing and restored view, and written the stage hint. Every subsequent
external call can change the receiver and append actions. -/
theorem restore_effects (env : Recovery α) (record : Record) (r : RestoreSignals)
    (hint : UInt8) (rx : ReceivedQuorum.Receiver) (old : r.oldView = rx.core.view)
    (agree : r.«matches» = true) (signs : r.signer = true) :
    (restoreOps r).foldl (restoreStep env record r hint) (rx,[]) =
      (restoreRemainder r).foldl (restoreStep env record r hint)
        ({rx with
          stage := hint
          core := {rx.core with
            view := if resolved r > rx.core.view then resolved r else rx.core.view
            high := r.lock.map fun v => ⟨v,env.lockId record⟩}}, []) := by
  have resume : resumeView r.proposal r.prepare r.timeout r.lock r.highTc = resolved r := rfl
  cases lock : r.lock.isSome <;> cases parent : r.parentQC <;> cases tc : r.highTc.isSome <;>
    by_cases later : resolved r > rx.core.view <;>
    simp only [restoreOps,restoreCheckpointWith,resume,old,lock,parent,tc,agree,signs,
      later,decide_true,decide_false,ite_true,ite_false,Bool.false_eq_true,
      List.foldl_append,List.foldl_cons,List.foldl_nil]
    <;> rfl

/-- The restore-complement specializes the stateful branch to the compiled
restore_round traversal. `env.invoke` supplies only its named descendants. -/
theorem receiver_restored (i : Inputs) (a g t : UInt64) (c : Config) (env : Recovery α)
    (r : Record) (ks : List Key) (entered : gate a g t (some (.ready c)) = .admitted)
    (fits : Capacity c) (live : i.prior.halted = false) (found : taken i c t = (ks,false,some r)) :
    let f := fun record rx => (restoreRound i c t env record rx).1
    runReceiver i a g t (some (.ready c)) f =
      some ((restoreRound i c t env r
        (CommitteeHandoff.receiver (handoffBase i c t) i.prior.tip t 0 c i.context)).1) :=
  restored i a g t c _ r ks entered fits live found

private def sampleConfig : Config := ⟨⟨⟨1,0⟩,0,0,0,10,0⟩,[7,8,9,10],0⟩

/-- Concrete late, ready input for which the dispatch abstraction alone
cannot establish normal entry. An accepted callback supplies the missing bound. -/
theorem debug_example :
    CompiledResume.dispatch 0 2 0 true (fun _ => some (.ready sampleConfig)) = .enter 3 true ∧
    outcome 0 0 3 (some (.ready sampleConfig)) = none ∧
    HeightResume.enter 0 0 3 (some (.ready sampleConfig)) = .enter 3 0 sampleConfig := by decide

end Sumeragi.CompiledEnter

namespace Sumeragi.CompiledEnter
open AppliedNotice

/-- All due records are checked before the signing key can consume its own. -/
theorem take_selected (ks : List Key) (h : UInt64) (m : Me) (k : Key) (r : Record)
    (checkTip : Record → Bool) (signs : m.signs = true)
    (allGood : ∀ x ∈ dueRecords (pruneKeys ks h) h, checkTip x = true)
    (atSlot : (pruneKeys ks h)[m.slot]? = some k)
    (atHeight : k.restore.filter (fun x => x.height == h) = some r) :
    takeRestore ks (some m) false h checkTip =
      ((pruneKeys ks h).set m.slot {k with restore := none}, false, some r) := by
  have checked := List.all_eq_true.mpr allGood
  simp [takeRestore,checked,Option.filter_some,signs,atSlot,atHeight]

theorem take_refused (ks : List Key) (h : UInt64) (m : Option Me) (aw : Bool) (r : Record)
    (checkTip : Record → Bool) (due : r ∈ dueRecords (pruneKeys ks h) h)
    (bad : checkTip r = false) :
    takeRestore ks m aw h checkTip = (pruneKeys ks h,true,none) := by
  have failed : ¬(dueRecords (pruneKeys ks h) h).all checkTip = true := by
    intro allGood
    have yes := List.all_eq_true.mp allGood r due
    simp [bad] at yes
  simp [takeRestore,failed]

/-- Precisely the extra frame needed to use the original receiver as the
handoff base. Height, view, votes, lock, committee and epoch need no frame. -/
theorem receiver_prior (i : Inputs) (a g t : UInt64) (c : Config) (restore)
    (entered : gate a g t (some (.ready c)) = .admitted) (fits : Capacity c)
    (noneDue : dueRecords (pruneKeys i.keys t) t = [])
    (stage : stageHint i = i.prior.stage)
    (member : (selected i c t).1.map Me.index = i.prior.core.myIndex)
    (proxy : (if i.hasTopology then i.newProxy else i.prior.core.proxy) = i.prior.core.proxy)
    (unanswered : (fun _ _ => false) = i.prior.core.answered) :
    runReceiver i a g t (some (.ready c)) restore =
      some (CommitteeHandoff.receiver i.prior i.prior.tip t 0 c i.context) := by
  rw [receiver i a g t c restore entered fits noneDue]
  have noR := no_restore i.keys (selected i c t).1 false t i.matchesTip noneDue
  have frame : handoffBase i c t = i.prior := by
    simp [handoffBase,stage,member,proxy,unanswered,taken,noR]
  rw [frame]

end Sumeragi.CompiledEnter

namespace Sumeragi.CompiledEnter

private def sampleInputs (saved : Option Record) : Inputs where
  prior := {
    config := ⟨11,0,[7,8,9,10],fun _ _ _ => true⟩
    core := ⟨0,0,VotePool.empty,none,fun _ => 1,none,fun _ _ => true,fun pk => pk == 7⟩
    stage := 2
    tip := 0
    halted := false
    awaiting := true
  }
  context := Vector.replicate 32 0
  probe := ⟨[⟨7,true,0,false,saved⟩],[],fun _ => some (.ready sampleConfig),
            none,fun _ _ _ _ => false⟩
  matchesTip := fun _ => true
  sameParent := true
  hasTopology := true
  currentHint := 1
  reconstructedHint := 0
  newProxy := fun _ => 0

private def sampleRecovery : Recovery RecoveryCall :=
  ⟨fun _ => ⟨true,true,false,none,none,none,some 4,none,0,false,false,false,false,true,
             false,false,true⟩,fun r => r.value,
   fun site _ s => (s,[site])⟩

/-- A four-member calculation at the abstract leaf interface.
The fresh key starts at zero. The same signing slot with a due lock restores
view four, requests the body, invokes the leader rules and tries to commit. -/
theorem fresh_and_restored_example :
    let i := sampleInputs none
    let j := sampleInputs (some ⟨1,17⟩)
    let post k := runReceiver k 0 0 1 (some (.ready sampleConfig))
      (fun r rx => (restoreRound k sampleConfig 1 sampleRecovery r rx).1)
    (post i).map (fun rx => (rx.core.height,rx.core.view,rx.core.myIndex,rx.stage)) =
      some (1,0,some 0,1) ∧
    (post j).map (fun rx => (rx.core.view,rx.core.high)) = some (4,some ⟨4,17⟩) ∧
    (restoreRound j sampleConfig 1 sampleRecovery ⟨1,17⟩
      (beforeTail j sampleConfig 1)).2 =
        [Sum.inr .wantLock,Sum.inr .propose,Sum.inr .tryCommit] := by
  exact ⟨rfl,rfl,rfl⟩

end Sumeragi.CompiledEnter

namespace Sumeragi.CompiledEnter

def configured (ks : List Key) : List (Nat × Nat × UInt64 × Bool) :=
  (ks.zipIdx.filter (fun (k, _) => k.configured)).map
    fun (k,i) => (i,k.pk,k.abstain,!k.unanchored)

/-- The observer can retain a local committee index, but gets no fresh
signing record. A signer maps the configured position back to the raw key
slot. A conflict clears both projections and requests the fault. -/
theorem select_eq (ks : List Key) (cs : List Nat) (h : UInt64) :
    let rows := configured ks
    selectKeys choose ks cs h =
      match classify h (candidates cs (rows.map fun (_, triple) => triple) 0) with
      | .observer =>
        let first := rows.findSome? (fun (slot, pk, _, _) =>
          (cs.idxOf? pk).map fun j => (slot,j))
        (first.map (fun (s, j) => ⟨s,j,false⟩),none,false)
      | .key slot member =>
        let raw := (rows[slot]?.map fun (s, _) => s).getD slot
        (some ⟨raw,member,true⟩,ks[raw]?.map Key.pk,false)
      | .conflict => (none,none,true) := by
  let rows := configured ks
  let triples := rows.map fun (_, triple) => triple
  let first := rows.findSome? (fun (slot, pk, _, _) =>
    (cs.idxOf? pk).map fun j => (slot,j))
  let observed (p : Option (Nat × Nat)) := p.map (fun (s,j) => Me.mk s j false)
  let raw (slot : Nat) := (rows[slot]?.map fun (s, _) => s).getD slot
  let fresh (m : Option Me) :=
    (((m.filter Me.signs).bind fun x => ks[x.slot]?).map Key.pk).map id
  have noFresh (p : Option (Nat × Nat)) : fresh (observed p) = none := by
    cases p with
    | none => rfl
    | some p => rcases p with ⟨_, _⟩; rfl
  have keyFresh (s j : Nat) : fresh (some ⟨s,j,true⟩) = ks[s]?.map Key.pk := by
    change (ks[s]?.map Key.pk).map id = ks[s]?.map Key.pk
    cases ks[s]? <;> rfl
  let body : Choice → Option Me × Option Nat × Bool := fun
    | .observer => (observed first, fresh (observed first), false)
    | .key s j => (some ⟨raw s,j,true⟩, fresh (some ⟨raw s,j,true⟩), false)
    | .conflict => (none,none,true)
  let result : Choice → Option Me × Option Nat × Bool := fun
    | .observer => (observed first, none, false)
    | .key s j => (some ⟨raw s,j,true⟩, ks[raw s]?.map Key.pk, false)
    | .conflict => (none,none,true)
  change body (choose triples cs h) = result (classify h (candidates cs triples 0))
  rw [choose_eq]
  cases classify h (candidates cs triples 0) with
  | conflict => rfl
  | key s j => exact congrArg (fun v => (some (Me.mk (raw s) j true),v,false)) (keyFresh (raw s) j)
  | observer => exact congrArg (fun v => (observed first,v,false)) (noFresh first)

end Sumeragi.CompiledEnter
