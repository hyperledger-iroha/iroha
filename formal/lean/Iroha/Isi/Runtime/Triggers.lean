import Iroha.Isi.Runtime.ObligationTypes
import Iroha.Isi.Registry.TriggerPolicy

/-! Tables of trigger registration and the checks `registration_metadata` shares between the baseline
trigger with explicit current-binding consent and the C10 trigger. Payload-only static analyses (IVM
program policy, nested Ironwood and SCCP instructions, metadata limits) are parameters of the payload
and of exactly the committed values they read. -/

namespace Iroha.Isi.Runtime.Triggers
open Obligation (Selection Def hostProfiles blocking)

inductive Kind | data | pipeline | time | byCall deriving DecidableEq

/-- A schedule's period, or another time filter. -/
inductive Time | schedule (period : Option Nat) | other deriving DecidableEq

structure Action where
  id : Nat
  owner : AccountId
  repeats : Option Nat
  kind : Kind
  /-- The canonical filter; only data filters have an owned scope. -/
  filter : Nat
  time : Option Time
  hasRetry : Bool
  deterministic : Bool
  mintable : Bool
  /-- `native_progress_attempts`: malformed, absent or a count. -/
  progress : Option (Option Nat)
  /-- Canonical executable, the contract calls it makes, and its bytecode hash for a raw IVM body. -/
  body : Nat
  calls : List Nat
  ivm : Option Nat
  proved : Bool
  enabled : Bool
  metadata : Nat

/-- One stored trigger of either registry. -/
structure Row where
  owner : AccountId
  kind : Kind
  repeats : Option Nat
  filter : Nat
  body : Nat
  metadata : Nat
  registeredHeight : Nat
  registeredMs : Nat
  progress : Option Nat
  /-- Data scope authorization: owned, or the grantee of the global permission. -/
  scope : Option (Option AccountId)
  deriving DecidableEq

inductive ConsentMode | currentBindings | captured (expectation : Nat) deriving DecidableEq

structure Consent where
  authority : AccountId
  executable : Nat
  mode : ConsentMode
  deriving DecidableEq

structure State where
  height : Nat
  nowMs : Nat
  canonical : Selection
  executing : Selection
  defs : Nat → Option Def
  /-- A trigger callback is executing. -/
  callback : Bool
  cadence : Nat
  cycles : Nat
  metadataBound : Nat
  /-- Valid committed execution-output policy with its two capacities. -/
  output : Option (Nat × Nat)
  /-- The committed list of accounts that may register triggers. -/
  registrars : Registry.TriggerPolicy.Registrars
  /-- Invocations an enacted validation-fee payout pins. -/
  pinned : List Nat
  /-- `account_owns_data_trigger_scope`, from the owner tables. -/
  ownsScope : AccountId → Nat → Bool
  rows : Nat → Option Row
  c10 : Nat → Option Row
  candidates : Nat → Option Kind
  active : Nat → Bool
  /-- `data_trigger_index`: the triggers indexed under their filter. -/
  indexed : Nat → Option Nat
  generation : Nat
  generations : Nat → Option Nat
  eligibility : Nat → Option Nat
  /-- Bytecode reference counts. -/
  blobs : Nat → Nat
  consents : Nat → Option Consent
  /-- The C10 execution marker of the transaction. -/
  c10Mark : Bool

structure Env where
  /-- `service_enabled` of deferred consent for a services profile; none is a catalog error. -/
  consentService : Nat → Option Bool
  ironwood : Selection → Action → Bool
  outbound : Selection → Action → Bool
  /-- Both trigger families use the ordinary IVM interface and committed trace ceiling. -/
  programOk : Action → Nat → Bool
  metadataOk : Action → Nat → Bool
  /-- Consent identity of the executable reference; none for proof-backed or unencodable bodies. -/
  identity : Action → Option Nat
  /-- `ExpectationV1::capture` from the canonical selection, then `check_at` under both selections. -/
  capture : Selection → Selection → (Nat → Option Def) → Nat → Action → Option Nat
  /-- Services profiles enabling the exact C10 execution service in the release catalog. -/
  c10ServicesProfiles : List Nat
  /-- The wire identifier of `RegisterTriggerC10V1`. -/
  triggerWire : Nat
  /-- Implementations the release catalog maps to the native IVM_C10 module. -/
  c10Implementations : List Nat

def registerPerm (owner : AccountId) : Perm := ⟨"CanRegisterTrigger", [owner.id]⟩
def globalPerm (owner : AccountId) : Perm := ⟨"CanRegisterGlobalDataTrigger", [owner.id]⟩

/-- `require_current_execution`. -/
def currentExecution (s : State) : Bool :=
  s.canonical.kernel == s.executing.kernel && s.canonical.commitment == s.executing.commitment &&
    s.canonical.services == s.executing.services && s.canonical.bindings == s.executing.bindings &&
    hostProfiles s.defs s.canonical == hostProfiles s.defs s.executing

def service (e : Env) (s : State) : Option Bool := e.consentService s.canonical.services

/-- `require_enabled`. -/
def requireEnabled (e : Env) (s : State) : Guards :=
  [(service e s == some true, .closed), (currentExecution s, .policy)]

/-- Counts over a finite enumeration of both registries. -/
def baselineCount (s : State) (ids : List Nat) (k : Kind) : Nat :=
  (ids.filter (fun i => (s.rows i).any (·.kind == k))).length
def candidateCount (s : State) (ids : List Nat) (k : Kind) : Nat :=
  (ids.filter (fun i => s.candidates i == some k)).length
def ownedCount (s : State) (ids : List Nat) (o : AccountId) : Nat :=
  (ids.filter (fun i => (s.rows i).any (fun r => r.kind == .data && r.owner == o))).length
def ownedCandidates (s : State) (ids : List Nat) (o : AccountId) : Nat :=
  (ids.filter (fun i => s.candidates i == some .data && (s.c10 i).any (·.owner == o))).length
def total (s : State) (ids : List Nat) (k : Kind) : Nat := baselineCount s ids k + candidateCount s ids k

/-- `validate_execution_output_registration`. -/
def outputGuards (s : State) (ids : List Nat) (r : Action) : Guards :=
  (s.output.isSome, .policy) ::
  (if (s.rows r.id).isSome || (s.c10 r.id).isSome then [] else match r.kind with
    | .pipeline => [(s.output.any (fun o => decide (total s ids .pipeline < o.1)), .policy)]
    | .time => [(s.output.any (fun o => decide (total s ids .time < o.2)), .policy)]
    | _ => [])

/-- `enforce_data_trigger_scope_and_capacity`. -/
def scopeGuards (w : World State) (ids : List Nat) (a : AccountId) (r : Action) : Guards :=
  if r.kind = .data then
    [(w.fam.ownsScope r.owner r.filter || (w.authz.direct a).contains (globalPerm r.owner), .unauthorized),
     (decide (total w.fam ids .data < 4096), .policy),
     (decide (ownedCount w.fam ids r.owner + ownedCandidates w.fam ids r.owner < 64), .policy)]
  else []

/-- Genesis, the owner itself, or the exact registration permission. -/
def mayRegister (w : World State) (a : AccountId) (r : Action) : Bool :=
  w.fam.height == 1 || a == r.owner || w.authz.holds a (registerPerm r.owner)

/-- The committed list admits the submitting account. Neither instruction here comes from a manifest. -/
def admitted (s : State) (a : AccountId) : Bool :=
  Registry.TriggerPolicy.admitted s.registrars (s.height == 1) false a

def isSchedule (r : Action) : Bool := match r.time with
  | some (.schedule _) => true
  | _ => false

def timeGuards (e : Env) (s : State) (r : Action) : Guards :=
  (match r.time with
   | some (.schedule (some p)) => [(p != 0, .policy), (decide (s.cadence ≤ p), .policy)]
   | _ => []) ++
  [(!r.hasRetry || isSchedule r, .policy), (r.progress.isSome, .malformed),
   (r.progress.all (·.isNone) || !s.callback, .policy), (r.progress.all (·.isNone) || isSchedule r, .policy),
   (r.time.isNone || !r.calls.any s.pinned.contains, .policy), (r.deterministic, .policy),
   (e.metadataOk r s.metadataBound, .policy), (r.mintable || r.repeats == some 1, .arithmetic)]

/-- `registration_metadata`, in order. -/
def metadataGuards (e : Env) (ids : List Nat) (current : Bool) (a : AccountId) (r : Action) (w : World State) :
    Guards :=
  let s := w.fam
  (if current then requireEnabled e s else []) ++
  [(admitted s a, .unauthorized), (e.ironwood s.executing r, .policy)] ++ outputGuards s ids r ++
  [(r.repeats != some 0, .policy), (!e.outbound s.executing r, .policy),
   (e.programOk r s.cycles, .policy)] ++ scopeGuards w ids a r ++
  [(mayRegister w a r, .unauthorized)] ++ timeGuards e s r

def newRow (a : AccountId) (r : Action) (s : State) : Row :=
  ⟨r.owner, r.kind, r.repeats, r.filter, r.body, r.metadata, s.height, s.nowMs, r.progress.join,
   if r.kind = .data then some (if s.ownsScope r.owner r.filter then none else some a) else none⟩

/-- `prepare_trigger_action`: none is a refusal, `some none` an inactive consent service. -/
def prepare (e : Env) (current : Bool) (s : State) (r : Action) : Option (Option Consent) :=
  match service e s with
  | none => none
  | some false => some none
  | some true =>
    match e.identity r with
    | none => none
    | some x =>
      if current then
        if currentExecution s then some (some ⟨r.owner, x, .currentBindings⟩) else none
      else (e.capture s.canonical s.executing s.defs s.height r).map fun exp => some ⟨r.owner, x, .captured exp⟩

end Iroha.Isi.Runtime.Triggers
