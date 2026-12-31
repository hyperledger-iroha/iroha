import Iroha.Core.Witness
import Iroha.Isi.Governance.AnonCatalog

/-!
# Success witnesses of the anonymous Parliament family

The positioned block-start pass (which starts qualification, advances the stage, draws, opens and
closes) is not a transaction, so the attempts below are written down in the state that pass leaves:
`started`, `stage`, drawn generations and open phases are fields of the attempt. Every witness is then
a real handler run. Opaque parameters (identifier derivations, proof verification, freezing of the
policy) are the concrete functions of `env` and of the state.
-/

namespace Iroha.Isi.Witness.Anon
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Anonymous
open Iroha.Isi.Governance.Parliament (Body Seat Status)

/-- A program that succeeds in a world has the same successful runs as any program that
reproduces them there. -/
theorem succeeds_of_runs {σ α : Type} {p q : Prog σ α} {w : World σ} (hp : p.succeeds w = true)
    (h : ∀ a w', p.run w = .ok (a, w') → q.run w = .ok (a, w')) : q.succeeds w = true := by
  obtain ⟨a, w', hr⟩ := Prog.succeeds_iff.1 hp
  exact Prog.succeeds_iff.2 ⟨a, w', h a w' hr⟩

def m (n : Nat) : AccountId := ⟨n⟩

def policy : Policy :=
  ⟨[.rules, .policy], 5, 10, 3, 5, 3, 100, 50, 10, fun _ => true, fun _ => 3, fun _ => 1⟩

def env : Env := ⟨fun c s => 2000 + c + s, fun a b q => 7000 + a + 10 * b.stage + q, fun _ _ _ => true,
  fun _ => true, fun _ => 512, fun a => a.proposalBytes + 4096, fun _ => none⟩

def citizens : Table AccountId Nat := [(m 11, 20), (m 12, 20), (m 13, 20), (m 14, 20), (m 15, 20)]

def aid : Nat := 2077

/-- The attempt as the block-start pass leaves it at stage 1, with qualification started at 90. -/
def a0 : Attempt :=
  ⟨aid, 77, 0, none, false, 0, false, 1, .active, policy, 0, 80, some 90, none, [], [], 512⟩

def seat (n : Nat) : Seat := ⟨n, m n⟩

/-- A drawn, feasible generation whose Rules election has seats 11, 12, 13 and whose Policy election
has seats 11, 12, 13; the invitation window is open (`now = 1000`, drawn at 950). -/
def drawn : Generation :=
  ⟨90, 99, [m 11, m 12, m 13, m 14, m 15],
   [⟨.rules, 0, 7001, [seat 11, seat 12, seat 13], [], [], [], none⟩,
    ⟨.policy, 0, 7002, [seat 11, seat 12, seat 13], [], [], [], none⟩], .drawn 950 true⟩

/-- A generation whose Rules election closed without a roster. -/
def failedGen : Generation :=
  ⟨90, 99, [m 11, m 12, m 13, m 14, m 15],
   [⟨.rules, 0, 7001, [seat 11, seat 12, seat 13], [], [], [], some true⟩], .drawn 950 true⟩

/-- A Rules Jury in its orientation phase and a Policy Jury, at stage 1. -/
def rulesBody : BodyState := ⟨500, [seat 11, seat 12, seat 13], [⟨0, 995, none⟩], none⟩

/-- The same jury in the reflection phase (5) with an open finding. -/
def findingBody : BodyState :=
  ⟨500, [seat 11, seat 12, seat 13], [⟨5, 1000, none⟩, ⟨4, 990, none⟩], some ⟨[], [], none⟩⟩

def st (a : Attempt) : State where
  height := 100
  now := 1000
  citizens := citizens
  snapshotOk := fun _ => true
  attempts := fun i => if i = aid then some a else none
  due := [aid]
  registrations := fun _ => none
  purpose := true
  candidatePolicy := true
  limit := some 10
  freeze := fun _ => some policy
  registration := some ⟨5, 1, 2⟩
  runtimeOriginal := some 77
  globalRoot := true
  admits := fun _ => true

def authz : Authz :=
  ⟨fun a => if a = m 11 then [canManage, CreateRuntimeUpgradeAttempt.canPropose] else [],
   fun _ => [], fun _ => none⟩

def mk (a : Attempt) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩, authz, st a⟩

/-- A request for a fresh attempt about content 55. -/
def request : Request := ⟨55, none, false, false, true, 0, [.rules, .policy]⟩

theorem create_succeeds : (CreateAttempt.exec env (m 14) request 0).succeeds (mk a0) = true := by
  decide +kernel
witness "iroha.governance.parliament.anonymous.attempt.create.v1" := create_succeeds

example : (CreateAttempt.exec env (m 14) { request with isSccp := true } 0).succeeds (mk a0) = false :=
  by decide +kernel

def economic (stage : EconomicStage) : Env :=
  { env with
    economic := fun _ => some ⟨[m 11], stage, some 20, fun _ => some 100⟩ }

def economicEnv := economic .second

example : (CreateAttempt.exec economicEnv (m 14) request 0).succeeds (mk a0) = false :=
  by decide +kernel

example : (Submit.exec economicEnv (m 11) aid (.escalateRisk 1) true).succeeds (mk a0) = false :=
  by decide +kernel

-- Without the authenticated predecessor there is no invitation pool.
example : candidates economicEnv (st a0) a0 = [] := by decide +kernel

example : economicCheck economicEnv a0 (.endorsePublicFinding 500 99) = false ∧
    economicCheck economicEnv a0 (.endorsePublicFinding 500 100) = true := by decide +kernel

/-- The motion's roll consists of accounts 20 through 43. Account 20
served in the first assembly. Account 44 joined at the review block. -/
def roll : List AccountId := (List.range 24).map (fun i => m (20 + i))

def initialAssembly : Attempt :=
  { a0 with
    id := 20
    status := .enacted
    generations := [{ drawn with candidates := roll }]
    bodies := [(.rules, { rulesBody with seats := [seat 20] })] }

def constitutional (a : Attempt) (accounts : List AccountId) : World State :=
  { mk a with fam :=
    { st a with
      citizens := accounts.map (fun who => (who, 20))
      registeredAt := fun who => some (if who.id == 44 then 90 else 89)
      progress := fun _ => some { reviewHeight := 90, currentSince := 975 }
      publicFit := fun _ _ => some (3, 1)
      attempts := fun i => if i = 20 then some initialAssembly else (st a).attempts i } }

def assembly : Attempt :=
  { a0 with policy :=
    { policy with
      required := [.rules, .policy, .confirmation]
      target := fun _ => 4 } }

def assent : Attempt :=
  { assembly with policy :=
    { assembly.policy with
      invitationMs := weekMs
      target := fun b => if b == .policy then 24 else 4
      alternateCap := fun _ => 0 } }

example :
    let w := constitutional assembly ([m 11] ++ roll ++ [m 44])
    let run := fun a => (Submit.exec (economic .first) (m 11) aid .registerInitialSortition true)
      |>.succeeds (constitutional assembly a)
    candidates (economic .first) w.fam assembly = roll ∧
      run (roll ++ [m 44]) = true ∧ run (roll.drop 1 ++ [m 44]) = false := by
  decide +kernel

-- Neither a late entrant nor a first-assembly member can fill a second
-- assembly seat. Assent invites the first member again. On a retry, the
-- original assembly itself uses the stored roll, not the review cutoff.
example :
    let s := (constitutional assembly (roll ++ [m 44])).fam
    let retry := { assembly with generations := initialAssembly.generations }
    candidates economicEnv s assembly = roll.drop 1 ∧
      candidates (economic .citizens) s assent = roll ∧
      confirmationPool (economic .citizens) s assent = [] ∧
      candidates (economic .first) { s with registeredAt := fun _ => some 99 } retry = roll := by
  decide +kernel

/-- The first attempt lapsed without a request. The second requested a draw
and failed to pass. The third retries the whole first assembly. -/
def repeatedFirst : Attempt := { assembly with id := aid + 2, sequence := 2 }

def repeatedWorld (accounts : List AccountId) (missing noRequest : Bool) : World State :=
  let w := constitutional repeatedFirst accounts
  let lapsed := { assembly with status := .rejected }
  let failed := { assembly with
    id := aid + 1, sequence := 1, status := .rejected,
    generations := if noRequest then [] else
      [{ drawn with candidates := roll.take 8 }, { drawn with candidates := roll }] }
  { w with fam := { w.fam with
    due := [repeatedFirst.id]
    attempts := fun i =>
      if i = aid then (if missing then none else some lapsed)
      else if i = aid + 1 then some failed
      else if i = repeatedFirst.id then some repeatedFirst else none } }

-- Eight of the original members can still staff the fitted juries. A new
-- registrant cannot supply the eighth seat, even with an old enough bond.
example :
    let draw := fun accounts missing noRequest =>
      (Submit.exec (economic .first) (m 11) repeatedFirst.id .registerInitialSortition true)
        |>.succeeds (repeatedWorld accounts missing noRequest)
    let withEntrant := roll.drop 1 ++ [m 45]
    let s := (repeatedWorld withEntrant false false).fam
    candidates (economic .first) s repeatedFirst = roll.drop 1 ∧
      draw (roll.take 8) false false = true ∧
      draw (roll.take 7 ++ [m 45]) false false = false ∧
      draw withEntrant false true = true ∧
      draw (roll ++ [m 45]) true false = false ∧
      draw (roll ++ [m 45]) true true = false := by decide +kernel

-- Only a new motion round can start over. A missing prefix does not
-- permit another registration cutoff or let a later request replace it.
example :
    let s := (repeatedWorld (roll ++ [m 44, m 45]) true false).fam
    let laterRound := { assembly with content := 99, id := env.attemptId 99 0 }
    rollOf env s repeatedFirst = .missing ∧
      candidates (economic .first) s repeatedFirst = [] ∧
      rollOf env s laterRound = .untaken ∧
      candidates (economic .first) s laterRound = roll ++ [m 45] := by decide +kernel

-- Later stages inherit the earliest 24, even if only 16 were available
-- to the assembly that passed. Its seated members are excluded for the
-- second assembly. The 90-day clock still starts at its own opening.
example :
    let s := (repeatedWorld (roll ++ [m 45]) false false).fam
    let passed := { repeatedFirst with
      status := .enacted, createdAt := 150, generations := [{ drawn with candidates := roll.take 16 }],
      bodies := initialAssembly.bodies }
    let next := { assent with content := 99, id := env.attemptId 99 0 }
    let state := { s with attempts := put s.attempts passed.id (some passed) }
    let later := fun stage =>
      { env with economic := fun _ => some ⟨[m 11], stage, some passed.id, fun _ => some 100⟩ }
    candidates (later .second) state next = roll.drop 1 ∧
      candidates (later .citizens) state next = roll ∧
      requestCheck (later .citizens) state next .registerInitialSortition = true ∧
      citizenApproval assent.policy passed.createdAt (150 + motionMs) 16 true false = true ∧
      citizenApproval assent.policy passed.createdAt (151 + motionMs) 16 true false = false := by
  decide +kernel

/-! ## Binding jury capacity and seating -/

-- Even a large electorate cannot raise the approved seat ceilings.
example :
    let requestDraw := fun (which : Env) (small : Body) =>
      let p := { assembly.policy with target := fun b => if b == small then 3 else 4 }
      (Submit.exec which (m 11) aid .registerInitialSortition true).succeeds
        (constitutional { assembly with policy := p } roll)
    requestDraw (economic .first) .policy = false ∧
      requestDraw economicEnv .confirmation = false ∧
      requestDraw (economic .first) .rules = true ∧
      requestDraw (economic .ordinary) .confirmation = true := by decide +kernel

def juryElection (b : Body) (sequence : Nat) : Election :=
  ⟨b, sequence, 7040, [seat 21, seat 22, seat 23, seat 24], [seat 25],
    [21, 22, 23], [24], none⟩

-- Three acceptances produce a redraw on either binding body of both
-- assemblies. An accepted alternate in rank order supplies the fourth.
example :
    let decision := juryElection .policy 0
    let confirmation := juryElection .confirmation 0
    let three := { decision with closed := some true }
    let filled := { decision with accepted := [25, 23, 22, 21], closed := some false }
    let roster := { rulesBody with seats := [seat 21, seat 22, seat 23, seat 25] }
    let sealedAttempt := { assembly with bodies := [(.policy, roster)] }
    seating (economic .first) assembly decision = .insufficient ∧
      seating economicEnv assembly confirmation = .insufficient ∧
      restoredClose (economic .first) assembly three .insufficient = true ∧
      restoredClose economicEnv assembly three .empty = false ∧
      restoredClose economicEnv assembly { decision with closed := some false } .sealed = false ∧
      seating economicEnv assembly filled = .sealed ∧
      restoredClose economicEnv sealedAttempt filled .sealed = true ∧
      restoredClose economicEnv sealedAttempt { filled with accepted := [21, 22, 23] } .sealed = false ∧
      seating economicEnv assembly (juryElection .rules 0) = .sealed ∧
      seating (economic .ordinary) assembly decision = .sealed ∧
      seating (economic .citizens) assent decision = .sealed ∧
      seating env assembly decision = .sealed := by decide +kernel

def policySeated : Attempt :=
  { assembly with bodies := [(.policy, { rulesBody with seats := [seat 21, seat 22, seat 23, seat 24] })] }

-- Confirmation at closure needs four *other* members. Its first request
-- cannot be an evidence record, whereas a strictly later retry may be.
example :
    let s := fun n => (constitutional policySeated (roll.drop 1 |>.take n)).fam
    let make := fun sequence height n status =>
      let e : Election := ⟨.confirmation, sequence, 8000, [], [], [], [], none⟩
      let g : Generation := ⟨height, 109, (roll.drop 5).take n, [e], status⟩
      restoredConfirmation economicEnv policySeated 100 sequence g
    confirmationAvailable economicEnv (s 7) policySeated = false ∧
      confirmationAvailable economicEnv (s 8) policySeated = true ∧
      confirmationAvailable (economic .ordinary) (s 7) policySeated = true ∧
      make 0 100 3 (.evidence 1000) = false ∧ make 0 100 3 .awaiting = false ∧
      make 0 100 4 .awaiting = true ∧ make 0 101 4 .awaiting = false ∧
      make 1 100 3 (.evidence 1000) = false ∧ make 1 101 3 (.evidence 1000) = true ∧
      make 1 101 3 .awaiting = false ∧ make 1 101 4 (.evidence 1000) = false := by
  decide +kernel

/-- Actual signed retry dispatch. The first draw left a missing roster,
and the eligible population may since have fallen. -/
def retryJury (which : Env) (b : Body) (members : Nat) : Option GStatus :=
  let selected := juryElection .policy 0
  let policyElection := { selected with closed := some true, accepted := [21, 22] }
  let confirmed := { selected with closed := some false, accepted := [21, 22, 23, 24], declined := [] }
  let confirmation : Election :=
    ⟨.confirmation, 0, 7041, [seat 25, seat 26, seat 27, seat 28], [], [25, 26], [], some true⟩
  let a := if b == .confirmation then policySeated else assembly
  let initial := if (which.economic a.content).any (fun e => e.stage == .second)
    then roll.drop 1 else roll
  let gs : List Generation := if b == .confirmation then
    [⟨90, 99, roll.drop 5, [confirmation], .drawn 900 true⟩,
      ⟨70, 79, initial, [confirmed], .drawn 700 true⟩]
    else [⟨90, 99, initial, [policyElection], .drawn 900 true⟩]
  let w := constitutional { a with generations := gs, riskLocked := true } ((roll.drop 1).take members)
  match (Submit.exec which (m 11) aid .registerSortitionRetry true).run w with
  | .error _ => none
  | .ok (_, next) => ((next.fam.attempts aid).bind (·.generations.head?)).map Generation.status

example :
    retryJury (economic .first) .policy 3 = some (.evidence 1000) ∧
      retryJury economicEnv .policy 4 = some .awaiting ∧
      retryJury economicEnv .confirmation 7 = some (.evidence 1000) ∧
      retryJury economicEnv .confirmation 8 = some .awaiting ∧
      retryJury (economic .ordinary) .policy 3 = some .awaiting ∧
      retryJury env .policy 3 = some .awaiting := by decide +kernel

def citizenDraw (accounts : List AccountId) : Option Nat :=
  match (Submit.exec (economic .citizens) (m 11) aid .registerInitialSortition true).run
      (constitutional assent accounts) with
  | .ok (_, w) => w.fam.citizenCounts aid
  | .error _ => none

-- Both two-thirds tests matter independently. A recused citizen is
-- excluded from the denominator of the contemporary representation test.
example :
    let left := roll.take 16
    let entrants := (List.range 9).map (fun i => m (44 + i))
    citizenDraw (roll.take 15) = none ∧
      citizenDraw ([m 11] ++ left ++ entrants.take 8) = some 24 ∧
      citizenDraw (left ++ entrants) = none := by decide +kernel

example :
    let w := constitutional assembly roll
    let atTime := fun t => { w with fam := { w.fam with now := t } }
    let submit := fun e t => (Submit.exec e (m 11) aid .registerInitialSortition true).succeeds
      (atTime t)
    let endMs := 975 + weekMs
    submit (economic .first) (endMs - 1) = true ∧ submit (economic .first) endMs = false ∧
      submit env endMs = true ∧ (lapseRequest (economic .first) (atTime endMs).fam assembly).isSome ∧
      (lapseRequest env (atTime endMs).fam assembly).isNone := by decide +kernel

example :
    let decideVote := citizenApproval assent.policy 50
    decideVote (50 + motionMs) 16 true false = true ∧
      decideVote (51 + motionMs) 16 true false = false ∧
      decideVote (50 + motionMs) 15 true false = false ∧
      decideVote (50 + motionMs) 16 true true = false := by decide +kernel

/-- A runtime upgrade attempt is created by its proposer from the one-use signed original 77. -/
theorem runtime_succeeds :
    (CreateRuntimeUpgradeAttempt.exec env (m 11) 77 true
      (.initial 9 true ⟨66, some (m 11), true, false, true, 0, [.rules, .policy]⟩)).succeeds (mk a0) = true := by
  decide +kernel
witness "iroha.governance.parliament.anonymous.runtime_upgrade.create.v1" := runtime_succeeds

/-- The plan authorizes exactly its named operator when neither signer holds the permission. -/
theorem bootstrap_proposer_only :
    let w := { mk a0 with fam := { st a0 with bootstrapProposer := some (m 12) } }
    let submits := fun signer => (CreateRuntimeUpgradeAttempt.exec env signer 77 true
      (.initial 9 true ⟨66, some signer, true, false, true, 0, [.rules, .policy]⟩)).succeeds w
    submits (m 12) = true ∧ submits (m 13) = false := by decide +kernel


theorem submit_succeeds : (Submit.exec env (m 11) aid (.escalateRisk 1) true).succeeds (mk a0) = true := by
  decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" := submit_succeeds

theorem escalate_succeeds : (EscalateRisk.exec env (m 11) aid 1 true).succeeds (mk a0) = true := by
  decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "EscalateRisk" := escalate_succeeds

theorem closeQualification_succeeds :
    (CloseQualificationEarly.exec env (m 11) aid true).succeeds (mk { a0 with stage := 0 }) = true := by
  decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "CloseQualificationEarly" :=
  closeQualification_succeeds

theorem initial_concrete : (RegisterInitialSortition.exec env (m 14) aid true).succeeds (mk a0) = true := by
  decide +kernel

/-- Any signer, here an arbitrary `b`, registers it. -/
theorem initial_succeeds (b : AccountId) :
    (RegisterInitialSortition.exec env b aid true).succeeds (mk a0) = true :=
  succeeds_of_runs initial_concrete (fun _ _ h => RegisterInitialSortition.permissionless h)
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "RegisterInitialSortition" :=
  initial_succeeds

/-- After the Rules election of generation 0 closed without a roster, a retry is registered. -/
theorem retry_concrete :
    (RegisterSortitionRetry.exec env (m 14) aid true).succeeds
      (mk { a0 with generations := [failedGen] }) = true := by decide +kernel

/-! ## V1 transcript boundary cases -/

def maximumPolicy : Policy :=
  { policy with
    required := [.rules, .agenda, .interest, .review, .coordination, .mpc, .fma,
      .oversight, .policy, .confirmation]
    target := fun _ => 1000
    alternateCap := fun _ => 1000 }

/-- At ten maximum roles the 16 MiB cap leaves 380,928 bytes for the full proposal.
An oversized actual frame is rejected independently of the reservation. -/
theorem creation_budget_boundary :
    let w := { mk a0 with fam := { st a0 with freeze := fun _ => some maximumPolicy } }
    let r := { request with pipeline := maximumPolicy.required }
    let admits := fun e => (CreateAttempt.exec e (m 14) r 0).succeeds w
    Capacity.initial maximumPolicy 380928 = some ⟨4515840, 12261376⟩ ∧
    admits { env with proposalBytes := fun _ => 380928 } = true ∧
    admits { env with proposalBytes := fun _ => 380929 } = false ∧
    admits { env with initialFrameBytes := fun _ => Capacity.maxBytes + 1 } = false := by
  decide +kernel

def tight : Attempt := { a0 with policy := maximumPolicy, proposalBytes := 350000 }
def smallPool : List AccountId := [m 11, m 12]
def first : Attempt :=
  (initialSortition (leastJury env tight) env.electionId tight aid 90 900 true smallPool).2
def second : Attempt :=
  (retrySortition (leastJury env first) env.electionId first aid 100 1000 (st first).snapshotOk smallPool).2

/-! ## Proposal-wide redraw lineage across attempt retries -/

/-- The initial draw was free. The single sortition retry consumed one redraw
and ended without a roster, then the block-start pass rejected the attempt. -/
def priorAttempt (ceiling : Nat) (runtime : Bool) : Attempt :=
  let base := { a0 with
    policy := { policy with maxRetries := 1, maxRedraws := ceiling }
    isRuntime := runtime
    operator := if runtime then some (m 11) else none }
  let start := (initialSortition (leastJury env base) env.electionId base aid 90 900 true smallPool).2
  { (retrySortition (leastJury env start) env.electionId start aid 95 950
      (st start).snapshotOk smallPool).2 with status := .rejected }

def retryWorld (prior current : Nat) (runtime : Bool) : World State :=
  let w := mk (priorAttempt prior runtime)
  { w with fam := { w.fam with
    due := []
    freeze := fun _ => some { policy with maxRedraws := current, invitationMs := 125 } } }

def retryCreator (runtime : Bool) : Prog State Unit :=
  let r := { request with content := 77 }
  if runtime then
    CreateRuntimeUpgradeAttempt.exec env (m 11) 77 true
      (.retry aid { r with isRuntime := true, operator := some (m 11) })
  else CreateAttempt.exec env (m 14) r 1

/-- Read the persisted prefix, ceiling and a separate freshly frozen field from
either creator, using the same content and exact predecessor for each run. -/
def retryRow (prior current : Nat) (runtime : Bool) : Option (Nat × Nat × Nat) :=
  match (retryCreator runtime).run (retryWorld prior current runtime) with
  | .error _ => none
  | .ok (_, w) => (w.fam.attempts (env.attemptId 77 1)).map fun a =>
      (a.redrawsBefore, a.policy.maxRedraws, a.policy.invitationMs)

theorem retry_ceiling_tightens_but_never_relaxes :
    retryRow 3 5 false = some (1, 3, 125) ∧ retryRow 3 2 false = some (1, 2, 125) ∧
    retryRow 3 5 true = some (1, 3, 125) ∧ retryRow 3 2 true = some (1, 2, 125) := by
  decide +kernel

theorem retry_requires_one_remaining_redraw :
    (retryCreator false).succeeds (retryWorld 1 5 false) = false ∧
    (retryCreator false).succeeds (retryWorld 3 1 false) = false ∧
    (retryCreator true).succeeds (retryWorld 1 5 true) = false ∧
    (retryCreator true).succeeds (retryWorld 3 1 true) = false ∧
    (CreateAttempt.exec env (m 14) request 0).succeeds (retryWorld 3 0 false) = true := by
  decide +kernel

theorem restore_checks_inheritance_and_remaining_redraw :
    let prior := priorAttempt 3 false
    let child := newAttempt env { request with content := 77 } 1 (retryWorld 3 5 false).fam
    restoredRedrawLink prior child = true ∧
    restoredRedrawLink prior { child with policy := { child.policy with maxRedraws := 4 } } = false ∧
    restoredRedrawLink prior { child with policy := { child.policy with maxRedraws := 1 } } = false ∧
    restoredRedrawLink prior { child with redrawsBefore := 0 } = false := by
  decide +kernel

def smallWorld (a : Attempt) (height : Nat) : World State :=
  { mk a with fam := { st a with citizens := citizens.take 2, height := height } }

/-- Two capacity-evidence generations fit. A third is already exhausted even
though a further small draw, the sequence and the redraw count would all fit. -/
theorem prospective_exhaustion :
    (RegisterInitialSortition.exec env (m 14) aid true).succeeds (smallWorld tight 90) = true ∧
    first.reservation = some ⟨4504880, 12261376⟩ ∧ first.exhausted = false ∧
    (RegisterSortitionRetry.exec env (m 14) aid true).succeeds (smallWorld first 100) = true ∧
    second.reservation = some ⟨4524848, 12261376⟩ ∧ second.redraws = 1 ∧
    second.exhausted = true ∧ second.status = .active ∧
    (RegisterSortitionRetry.exec env (m 14) aid true).succeeds (smallWorld second 101) = false ∧
    (retrySortition (leastJury env second) env.electionId second aid 101 1100 (st second).snapshotOk
      smallPool).2.reservation = none := by
  decide +kernel

/-- A grown pool charges the larger snapshot and invitations. Only a separate
Confirmation generation can use the remaining Confirmation reservation. -/
theorem grown_retry_and_confirmation :
    let grown := (retrySortition (leastJury env first) env.electionId first aid 100 1000 (st first).snapshotOk
      (eligible (st first) first.policy.minimumBond)).2
    let confirm : Generation :=
      ⟨120, 129, smallPool, [⟨.confirmation, 0, 8000, [], [], [], [], none⟩], .evidence 1200⟩
    (RegisterSortitionRetry.exec env (m 14) aid true).succeeds (mk first) = true ∧
    grown.reservation = some ⟨4530224, 12261376⟩ ∧ grown.exhaustionSequence = some 0 ∧
    grown.exhausted = false ∧
    Capacity.reserve grown.policy grown.proposalBytes (confirm :: grown.generations) =
      some ⟨4547120, 4594688⟩ := by
  decide +kernel

/-- Any signer, here an arbitrary `b`, registers it. -/
theorem retry_succeeds (b : AccountId) :
    (RegisterSortitionRetry.exec env b aid true).succeeds
      (mk { a0 with generations := [failedGen] }) = true :=
  succeeds_of_runs retry_concrete (fun _ _ h => RegisterSortitionRetry.permissionless h)
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "RegisterSortitionRetry" :=
  retry_succeeds

/-- Member 11 accepts its drawn Rules seat. -/
theorem respond_succeeds :
    (RecordInvitationResponse.exec env (m 11) aid 7001 .rules true true).succeeds
      (mk { a0 with generations := [drawn] }) = true := by decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "RecordInvitationResponse" :=
  respond_succeeds

/-- The orientation phase of the Rules Jury is closed early. -/
theorem closePhase_succeeds :
    (ClosePhaseEarly.exec env (m 11) aid 500 0 true).succeeds
      (mk { a0 with bodies := [(.rules, rulesBody)] }) = true := by decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "ClosePhaseEarly" :=
  closePhase_succeeds

/-- Member 13 recuses itself during the reflection phase. -/
theorem absence_succeeds :
    (RecordAttemptAbsence.exec env (m 13) aid 500 13 true).succeeds
      (mk { a0 with bodies := [(.rules, findingBody)] }) = true := by decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "RecordAttemptAbsence" :=
  absence_succeeds

/-- Member 12 endorses the finding root 42. -/
theorem endorse_succeeds :
    (EndorsePublicFinding.exec env (m 12) aid 500 42 true).succeeds
      (mk { a0 with bodies := [(.rules, findingBody)] }) = true := by decide +kernel
witness "iroha.governance.parliament.anonymous.transition.submit.v1" / "EndorsePublicFinding" :=
  endorse_succeeds

/-- Member 11 registers a credential commitment for its drawn Policy Jury seat. -/
theorem credential_succeeds :
    (RegisterCredential.exec env (m 11) aid 7002 99).succeeds (mk { a0 with generations := [drawn] }) = true := by
  decide +kernel
witness "iroha.governance.parliament.credential.register.v1" := credential_succeeds

end Iroha.Isi.Witness.Anon
