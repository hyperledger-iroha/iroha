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
  ⟨[.rules, .policy], 5, 10, 3, 5, 3, 100, 50, 10, fun _ => true, fun _ => 3⟩

def env : Env := ⟨fun c s => 2000 + c + s, fun a b q => 7000 + a + 10 * b.stage + q, fun _ _ _ => true,
  fun _ => true⟩

def citizens : Table AccountId Nat := [(m 11, 20), (m 12, 20), (m 13, 20), (m 14, 20), (m 15, 20)]

def aid : Nat := 2077

/-- The attempt as the block-start pass leaves it at stage 1, with qualification started at 90. -/
def a0 : Attempt :=
  ⟨aid, 77, 0, none, false, 0, false, 1, .active, policy, 0, 80, some 90, none, [], []⟩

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
