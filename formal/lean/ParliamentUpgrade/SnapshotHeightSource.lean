import ParliamentUpgrade.RestoreSource

/-! Generated from Core's restored-attempt height checks. Heights project the
unsigned fields, erasing positions and timestamps. Every realized anchor inspected
by the native method is represented. The full World gate binds the same attempt
map to both validation passes, with separate observations for external services. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn draw(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/restore.rs::pub(crate) fn validate_restored_height_v1(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/restore.rs::pub(crate) fn validate_restored_retry_v1<
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn validate_cut(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::fn validate_sccp_proposals(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::fn restore_attempt_refusal(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::fn validate_runtime_enactments(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub(crate) fn supports_production_effect(
-- Rust: crates/iroha_core/src/runtime/catalog/parliament_runtime_enactment.rs::pub(crate) fn require_production_support(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::fn restore_digest_refusal(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/ballot_capacity.rs::pub(crate) fn validated_parameters(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn election_credentials(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn derived_due_index(

namespace ParliamentUpgrade.SnapshotHeight
open RestoreRust (Row)

structure Closure where
  opening : Nat
  clock : Nat
  closed : Nat
  deriving Inhabited

def Closure.ofBallot (r : BindingRust.BallotRecord) : Closure :=
  ⟨r.openingHeight, r.clockHeight, r.closeHeight⟩

structure Election where
  requested : Nat
  pulse : Nat
  closed : Option Nat
  deriving Inhabited

/-- Preserve the first assent request's historical count. Its coverage
belongs to structural validation and has no effect on the height checks. -/
inductive GenerationStatus
  | awaitingPulse
  | capacityEvidence
  | drawn (atHeight : Nat)
  | assentAwaitingPulse (eligible : Nat)
  | assentDrawn (eligible atHeight : Nat)
  deriving Inhabited

structure Generation where
  requested : Nat
  slot : Nat
  status : GenerationStatus
  elections : List Election
  deriving Inhabited

/-- The draw accessor is shared by the slot and election pulse checks. -/
def Generation.drawnAt (g : Generation) : Option Nat :=
  match g.status with
  | .drawn h | .assentDrawn _ h => some h
  | _ => none

structure Body where
  sealedAt : Nat
  requested : Nat
  pulse : Nat
  phases : List Nat
  conclusion : Option Nat
  deriving Inhabited

inductive Rejection
  | ballot (closure : Closure)
  | confirmationCapacity (closure : Closure)
  | publicFinding (atHeight : Nat)
  | exhausted (atHeight : Nat)
  | requestLapsed (atHeight : Nat)
  deriving Inhabited

structure Facts where
  qualificationStart : Option Nat := none
  qualificationEnd : Option Nat := none
  generations : List Generation := []
  bodies : List Body := []
  rejection : Option Rejection := none
  execution : Option Nat := none
  deriving Inhabited

def future (cut anchorHeight : Nat) : Bool := decide (anchorHeight > cut)

def futureClosure (cut : Nat) (c : Closure) : Bool :=
  future cut c.opening || decide (c.clock > cut) || future cut c.closed

def futureBinding (cut : Nat) (row : Row) : Bool :=
  decide (row.1.requestHeight > cut) ||
  decide (row.1.pulseHeight > cut) ||
  decide (row.1.height > cut) ||
  match row.2 with
  | .ballot b => futureClosure cut (.ofBallot b.record)
  | .finding .. => false

def futureGeneration (cut : Nat) (g : Generation) : Bool :=
  decide (g.requested > cut) ||
  (g.drawnAt.any fun a => decide (g.slot > cut) || future cut a) ||
  g.elections.any fun e => decide (e.requested > cut) ||
    (g.drawnAt.isSome && decide (e.pulse > cut)) || e.closed.any (future cut)

def futureBody (cut : Nat) (b : Body) : Bool :=
  future cut b.sealedAt || decide (b.requested > cut) ||
  decide (b.pulse > cut) || b.phases.any (future cut) || b.conclusion.any (future cut)

def futureRejection (cut : Nat) : Rejection → Bool
  | .ballot c | .confirmationCapacity c => futureClosure cut c
  | .publicFinding h | .exhausted h | .requestLapsed h => future cut h

def validate (cut : Nat) (facts : Facts) (results : List Row) (certificate : Option (List Row)) : Bool :=
  !(facts.qualificationStart.any (future cut) || facts.qualificationEnd.any (future cut) ||
    facts.generations.any (futureGeneration cut) || facts.bodies.any (futureBody cut) ||
    results.any (futureBinding cut) || facts.rejection.any (futureRejection cut) ||
    certificate.any (fun rows => rows.any (futureBinding cut)) || facts.execution.any (future cut))

structure StoredAttempt where
  id : Nat
  facts : Facts
  results : List Row
  certificate : Option (List Row)

/-- The remaining World validations may independently refuse. This projection records
success only and reads all (table key, attempt) pairs from the same committed cut. -/
def validateCut (cut : Nat) (tablesSelected remaining : Bool) (attempts : List (Nat × StoredAttempt)) : Bool :=
  tablesSelected && (attempts.all fun (key, a) => key == a.id && validate cut a.facts a.results a.certificate) &&
  remaining

/-- A World board carries its complete raw record through the boxed payload. Its remaining
fields project the height checks and the attempt used to group the credential inputs. -/
structure Board where
  scope : Nat
  owner : Nat
  payload : Nat
  opening : Option Nat
  casting : Option Nat
  entryHeights : List Nat
  closure : Option Closure
  deriving Inhabited

def boardAdmitted (height : Nat) (known : Nat → Bool) (b : Board) : Bool :=
  !(b.opening.any (future height) || b.casting.any (future height) ||
    b.entryHeights.any (future height) || b.closure.any (futureClosure height)) &&
  !(b.opening.any (fun opened => decide (opened < height)) && b.casting.isNone) && known b.owner

abbrev BootstrapId := Nat × Nat
abbrev Registrations := List (Nat × Nat)

/-- Pure projections and primitive observations for one immutable World snapshot.
Lists enumerate native maps in key order. Local refusal is observable as unsuccessful
validation. For the authority reader, outer none is failure and some none is absence. -/
structure WorldChecks (A : Type) where
  /-- Installation on the selected family in MEMBERS order. None is a local read failure. -/
  installed : Option (Fin 5 → Bool)
  registrations : Registrations
  /-- Height and full Network input index projected from a boxed credential record. -/
  registrationSource : Nat → Nat × Nat
  boards : List Board
  due : List (Nat × List Nat)
  receipts : List (Nat × Nat)
  accepted : A → List Nat
  terminal : A → Bool
  production : A → Bool
  supportedKind : A → Bool
  /-- Mandatory retained-motion, qualification, recusal and predecessor check for economic attempts. -/
  economicAdmission : Nat → List (Nat × A) → A → Bool
  /-- The proposer's canonical account on an economic attempt, absent for other kinds. -/
  economicProposer : A → Option Nat
  /-- Selected G3 owner and unrestricted production handlers on this cut. -/
  productionSupport : Bool
  /-- The retry validator observes the exact predecessor in the same immutable map. -/
  retry : List (Nat × A) → A → Bool
  /-- Observations of the same cut's live budgets, due index and proposal projection. -/
  capacity : List (Nat × A) → List (Nat × List Nat) → Bool
  sccpProposals : Nat → List (Nat × A) → Bool
  /-- Native receipt joins and admission in canonical order at each original height. -/
  enactments : Nat → List (Nat × A) → List (Nat × Nat) → Bool
  chain : Nat
  purpose : A → Option BootstrapId
  authority : Nat → Nat → Nat → Option (Option BootstrapId)
  credentials : Nat → Nat → A → (List Nat → Registrations) → List Board → Bool

def tablesAdmitted (w : WorldChecks A) (attempts : List (Nat × A)) : Bool :=
  w.installed.any fun has => (has 0 || attempts.isEmpty) && (has 1 || w.registrations.isEmpty) &&
    (has 2 || w.boards.isEmpty) && (has 3 || w.due.isEmpty) && (has 4 || w.receipts.isEmpty)

def openProposers (w : WorldChecks A) (attempts : List (Nat × A)) : List Nat :=
  attempts.filterMap fun (_, a) => if w.terminal a then none else w.economicProposer a

def derivedDue (w : WorldChecks A) (attempts : List (Nat × A)) : List (Nat × List Nat) :=
  attempts.filterMap fun (id, a) => if w.terminal a then none else
    some (id, (w.boards.filter (fun b => b.owner == id)).map Board.scope)

def electionCredentials (r : Registrations) (accepted : List Nat) : Registrations :=
  accepted.filterMap fun a => (r.lookup a).map (fun value => (a, value))

def registrationSources (w : WorldChecks A) : List (Nat × Nat) :=
  w.registrations.map (fun pair => w.registrationSource pair.2)

def sourcePositionsAdmitted (w : WorldChecks A) : Bool :=
  decide (registrationSources w).Nodup &&
    (registrationSources w).all (fun slot => decide (slot.2 < 2^32))

def authorize (w : WorldChecks A) (network height : Nat) (a : A) (cached : Option BootstrapId) :
    Option (Option BootstrapId) := do
  match w.purpose a with
  | none => return cached
  | some required =>
    let found ← match cached with
      | none => w.authority w.chain network height
      | some _ => pure cached
    guard (found = some required)
    return found

/-- Structural validation precedes the authority read and the credentials check. A
consumed board group is removed before the next attempt just as in the native map. -/
def checkWorldAttempts (cut network : Nat) (structural : Nat → A → Bool) (w : WorldChecks A) :
    List (Nat × A) → Option BootstrapId → List Board → Bool
  | [], _, _ => true
  | (key, a) :: tail, cached, boards =>
    structural network a && (authorize w network cut a cached).any (fun next =>
      w.credentials network cut a (electionCredentials w.registrations)
        (boards.filter (fun b => b.owner == key)) &&
      checkWorldAttempts cut network structural w tail next (boards.filter (fun b => b.owner != key)))

/-- Success projection of the production World check. The compared due rows are in
map order. The dedicated simulator mutation is disabled on the production path. -/
def validateWorldCut (cut network : Nat) (heights : A → StoredAttempt) (structural : Nat → A → Bool)
    (w : WorldChecks A) (attempts : List (Nat × A)) : Bool :=
  let accepted := attempts.flatMap (fun pair => w.accepted pair.2)
  tablesAdmitted w attempts &&
    decide (openProposers w attempts).Nodup &&
    (attempts.all fun pair => w.economicAdmission network attempts pair.2 &&
      (!w.production pair.2 || (w.supportedKind pair.2 && (w.terminal pair.2 || w.productionSupport)))) &&
    decide (w.due.length ≤ 16) &&
    (attempts.all fun (key, a) => let st := heights a
      key == st.id && validate cut st.facts st.results st.certificate) &&
    w.due == derivedDue w attempts &&
    ((w.installed.any fun has => !has 0 || w.capacity attempts w.due) &&
      w.sccpProposals network attempts && w.enactments cut attempts w.receipts) &&
    (w.registrations.all fun pair => accepted.contains pair.1) &&
    sourcePositionsAdmitted w &&
    (w.boards.all fun b => boardAdmitted cut (fun id => attempts.any (fun pair => pair.1 == id)) b) &&
    checkWorldAttempts cut network (fun n a => structural n a && w.retry attempts a)
      w attempts none w.boards

end ParliamentUpgrade.SnapshotHeight
