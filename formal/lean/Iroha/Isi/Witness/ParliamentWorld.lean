import Iroha.Core.Witness
import Iroha.Isi.Governance.ParliamentCatalogBallots

/-!
# Success witnesses of the plain Parliament attempt: the scenario

One attempt over the pipeline `[Rules (public), Policy (hidden)]` is driven from its creation to a
certificate with the model's own reducers. Every later world is the result of running the earlier
steps (`go`), so each witness exhibits success in a state that the model itself reaches. Opaque
parameters (pulse and signature verification, draws, canonical encodings) are the concrete
functions of `env` and `crypto`; this file holds the world and the witnesses of the attempt
creation, the qualification and the election steps. Deliberation and ballots are in
`ParliamentBodies` and `ParliamentBallots`.
-/

namespace Iroha.Isi.Witness.Parliament
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Parliament

/-- A program that succeeds in a world has the same successful runs as any program that
reproduces them there. -/
theorem succeeds_of_runs {σ α : Type} {p q : Prog σ α} {w : World σ} (hp : p.succeeds w = true)
    (h : ∀ a w', p.run w = .ok (a, w') → q.run w = .ok (a, w')) : q.succeeds w = true := by
  obtain ⟨a, w', hr⟩ := Prog.succeeds_iff.1 hp
  exact Prog.succeeds_iff.2 ⟨a, w', h a w' hr⟩

def m (n : Nat) : AccountId := ⟨n⟩

def timed : Timed := ⟨10, 10, 10, 5, 10, 2, 3⟩

/-- Pulse height 109 (delay 5, epoch 10 from height 100), invitations open for 10 blocks. -/
def env : Env where
  height := 100
  beacon := 7
  committee := fun _ => 3
  invitationBlocks := 10
  findingBlocks := 20
  timed := timed
  minDelay := 5
  candidates := some [m 11, m 12, m 13, m 14, m 15]
  pulse := fun _ _ _ => true
  pulseAt := fun _ _ => true
  pqOpening := fun _ _ => none
  draw := fun _ snap _ _ => (snap.take 3, snap.drop 3)
  assignment := fun _ a => a.id
  bodyId := fun e _ => 900 + e
  ballotId := fun b q => 5000 + b + q
  tleId := fun i k b r => i + k + b + r
  tleKey := fun _ => true
  findingRoot := fun r _ => r
  canonicalCert := fun _ => true

def crypto : Crypto where
  participant := fun _ a => a.id
  registration := fun _ _ _ => true
  chunk := fun _ _ _ => true
  release := fun _ _ _ => some (2, 1, 0)
  regRoot := fun l => l.length + 1
  survivorRoot := fun l d => l.length + d.length + 1
  corpusRoot := fun n => n + 100

def venv : VEnv :=
  ⟨env, crypto, 5, fun _ => 2, 4, 10, fun _ => true⟩

/-- The attempt identifier is `1000 + content + sequence`. -/
def attemptId : Nat := 1077

def req (id : Nat) (e : Nat) (b : Body) : Request :=
  ⟨id, e, b, 0, attemptId, 5, 3, 100, 109, 7, true⟩

def fam0 : State where
  venv := venv
  attempts := fun _ => none
  hosts := fun c => if c = 77 then some ⟨false, true, .active⟩ else none
  lifecycles := fun _ => none
  stores := fun _ => true
  makeInitial := fun _ _ => [req 1 101 .rules, req 2 102 .policy]
  makeConfirmation := fun _ _ => req 3 103 .confirmation

/-- Member 11 may manage Parliament. -/
def w0 : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩,
   ⟨fun a => if a = m 11 then [canManage] else [], fun _ => [], fun _ => none⟩, fam0⟩

/-- The world after a step; a refused step leaves it unchanged (and the next witness then fails). -/
def go (p : Prog State Unit) (w : World State) : World State :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

/-- The chain height. -/
def at_ (h : Nat) (w : World State) : World State :=
  { w with fam := { w.fam with venv := { w.fam.venv with env := { w.fam.venv.env with height := h } } } }

def proposal : Proposal := ⟨77, false, false, true, true, true, true, true, 0, [(.rules, false), (.policy, true)]⟩
def chain : Chain := ⟨fun c s => 1000 + c + s, some 10, 5⟩

theorem create_succeeds :
    (CreateParliamentGovernanceAttempt.exec chain (m 11) proposal 0).succeeds w0 = true := by
  decide +kernel
witness "iroha.governance.parliament.attempt.create.v1" := create_succeeds

/-- Keep the manager, the retained host and all other preconditions of the successful call. -/
theorem manager_cannot_create_economic_mandate :
    (CreateParliamentGovernanceAttempt.exec chain (m 11) { proposal with isEconomic := true } 0).succeeds
      w0 = false := by decide +kernel

def w1 : World State := go (CreateParliamentGovernanceAttempt.exec chain (m 11) proposal 0) w0

theorem submit_succeeds :
    (SubmitParliamentLifecycleTransition.exec (m 11) attemptId (.escalateRisk 1) true).succeeds w1 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" := submit_succeeds

theorem escalate_succeeds : (EscalateRisk.exec (m 11) attemptId 1 true).succeeds w1 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "EscalateRisk" := escalate_succeeds

def w2 : World State := go (EscalateRisk.exec (m 11) attemptId 1 true) w1

theorem qualify_succeeds : (CompleteQualification.exec (m 11) attemptId true).succeeds w2 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "CompleteQualification" := qualify_succeeds

def w3 : World State := go (CompleteQualification.exec (m 11) attemptId true) w2

/-- The canonical initial batch of both bodies. -/
theorem initial_succeeds : (RegisterInitialSortition.exec (m 11) attemptId true).succeeds w3 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RegisterInitialSortition" :=
  initial_succeeds

/-- The same batch, requested explicitly. -/
theorem request_succeeds :
    (RegisterSortitionRequest.exec (m 11) attemptId [req 1 101 .rules, req 2 102 .policy] true).succeeds
      w3 = true := by decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RegisterSortitionRequest" :=
  request_succeeds

def w4 : World State := go (RegisterInitialSortition.exec (m 11) attemptId true) w3

/-- The verified pulse at height 109 draws both bodies. -/
theorem pulse_concrete :
    (ConsumeSortitionPulseBatch.exec (m 14) attemptId [1, 2] 7 109 5000 true).succeeds w4 = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem pulse_succeeds (b : AccountId) :
    (ConsumeSortitionPulseBatch.exec b attemptId [1, 2] 7 109 5000 true).succeeds w4 = true :=
  succeeds_of_runs pulse_concrete (fun _ _ h => ConsumeSortitionPulseBatch.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "ConsumeSortitionPulseBatch" :=
  pulse_succeeds

def w5 : World State :=
  at_ 110 (go (ConsumeSortitionPulseBatch.exec (m 14) attemptId [1, 2] 7 109 5000 true) w4)

theorem invite_concrete :
    (BeginInvitationAcceptance.exec (m 14) attemptId 101 true).succeeds w5 = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem invite_succeeds (b : AccountId) :
    (BeginInvitationAcceptance.exec b attemptId 101 true).succeeds w5 = true :=
  succeeds_of_runs invite_concrete (fun _ _ h => BeginInvitationAcceptance.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "BeginInvitationAcceptance" :=
  invite_succeeds

def w6 : World State :=
  go (BeginInvitationAcceptance.exec (m 14) attemptId 102 true)
    (go (BeginInvitationAcceptance.exec (m 14) attemptId 101 true) w5)

/-- No seat accepted before the window closed: the election fails. -/
theorem noRoster_concrete :
    (FailBodyElectionNoRoster.exec (m 14) attemptId 101 true).succeeds (at_ 120 w6) = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem noRoster_succeeds (b : AccountId) :
    (FailBodyElectionNoRoster.exec b attemptId 101 true).succeeds (at_ 120 w6) = true :=
  succeeds_of_runs noRoster_concrete (fun _ _ h => FailBodyElectionNoRoster.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "FailBodyElectionNoRoster" :=
  noRoster_succeeds

/-- A drawn member accepts its seat. -/
theorem respond_succeeds :
    (RecordInvitationResponse.exec (m 11) attemptId 101 .rules true true).succeeds w6 = true := by
  decide +kernel
witness "iroha.governance.parliament.transition.submit.v1" / "RecordInvitationResponse" :=
  respond_succeeds

/-- Members 11, 12 and 13 accept both seats. -/
def accept (e : Nat) (b : Body) (w : World State) : World State :=
  go (RecordInvitationResponse.exec (m 13) attemptId e b true true)
    (go (RecordInvitationResponse.exec (m 12) attemptId e b true true)
      (go (RecordInvitationResponse.exec (m 11) attemptId e b true true) w))

def w7 : World State := at_ 120 (accept 102 .policy (accept 101 .rules w6))

theorem seal_concrete :
    (SealBodyRoster.exec (m 14) attemptId 101 true).succeeds w7 = true := by decide +kernel

/-- Any signer, here an arbitrary `b`, submits it. -/
theorem seal_succeeds (b : AccountId) :
    (SealBodyRoster.exec b attemptId 101 true).succeeds w7 = true :=
  succeeds_of_runs seal_concrete (fun _ _ h => SealBodyRoster.permissionless h)
witness "iroha.governance.parliament.transition.submit.v1" / "SealBodyRoster" := seal_succeeds

/-- The world with both rosters sealed; the Rules Jury is body 1001 and the Policy Jury 1002. -/
def w8 : World State :=
  go (SealBodyRoster.exec (m 14) attemptId 102 true) (go (SealBodyRoster.exec (m 14) attemptId 101 true) w7)

end Iroha.Isi.Witness.Parliament
