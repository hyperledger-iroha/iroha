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

def economicEnv : Env :=
  { env with
    economic := fun _ => some ⟨[m 11], (· == [m 12, m 13, m 14, m 15]), [m 14],
      fun instanceId => if instanceId == 500 then some 100 else none⟩ }

example : (CreateAttempt.exec economicEnv (m 14) request 0).succeeds (mk a0) = false :=
  by decide +kernel

example : (Submit.exec economicEnv (m 11) aid (.escalateRisk 1) true).succeeds (mk a0) = false :=
  by decide +kernel

example : candidates economicEnv (st a0) a0 = [m 12, m 13, m 15] := by decide +kernel

example : economicCheck economicEnv a0 (.endorsePublicFinding 500 99) = false ∧
    economicCheck economicEnv a0 (.endorsePublicFinding 501 100) = false ∧
    economicCheck economicEnv a0 (.endorsePublicFinding 500 100) = true := by decide +kernel

example :
    let missing := { env with economic := fun _ => some ⟨[], fun _ => false, [], fun _ => none⟩ }
    candidates missing (st a0) a0 = [] ∧
    candidates env (st a0) a0 = [m 11, m 12, m 13, m 14, m 15] := by decide +kernel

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
def first : Attempt := (initialSortition env.electionId tight aid 90 900 true smallPool).2
def second : Attempt := (retrySortition env.electionId first aid 100 1000 true smallPool).2

/-! ## Proposal-wide redraw lineage across attempt retries -/

/-- The initial draw was free. The single sortition retry consumed one redraw
and ended without a roster, then the block-start pass rejected the attempt. -/
def priorAttempt (ceiling : Nat) (runtime : Bool) : Attempt :=
  let base := { a0 with
    policy := { policy with maxRetries := 1, maxRedraws := ceiling }
    isRuntime := runtime
    operator := if runtime then some (m 11) else none }
  let start := (initialSortition env.electionId base aid 90 900 true smallPool).2
  { (retrySortition env.electionId start aid 95 950 true smallPool).2 with status := .rejected }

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
    (retrySortition env.electionId second aid 101 1100 true smallPool).2.reservation = none := by
  decide +kernel

/-- A grown pool charges the larger snapshot and invitations. Only a separate
Confirmation generation can use the remaining Confirmation reservation. -/
theorem grown_retry_and_confirmation :
    let grown := (retrySortition env.electionId first aid 100 1000 true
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

example :
    let w := mk { a0 with bodies := [(.rules, findingBody)] }
    let endorses := fun root => (EndorsePublicFinding.exec economicEnv (m 12) aid 500 root true).succeeds w
    endorses 99 = false ∧ endorses 100 = true := by decide +kernel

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
