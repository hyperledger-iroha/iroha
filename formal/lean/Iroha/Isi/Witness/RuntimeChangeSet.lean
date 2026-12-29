import Iroha.Core.Witness
import Iroha.Isi.Runtime.ParliamentBootstrap
import Iroha.Isi.Runtime.ParliamentCandidate
import Iroha.Isi.Runtime.ChangeSetCatalog
import Iroha.Isi.Runtime.ChildAttest

/-! Success witnesses of the change-set instructions: the support attestation of a universal change
set, the child-administrator actions (schedule, cancel, rotate), the child support attestation and the
Taira activations and the separate unanimous Parliament candidate schedule. Cryptographic
and release projections are abstract. The candidate witness checks key and plan order. -/

namespace Iroha.Isi.Witness.RuntimeChangeSet
open Iroha.Isi.Runtime Iroha.Isi.Runtime.ChangeSets

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def crypto : Crypto :=
  ⟨fun _ => true, fun rule _ _ _ => rule == .committed, fun _ _ => true, 0, fun _ _ _ => true, fun _ => true⟩

def keys : Keys := ⟨fun _ => 1, fun _ _ => true, fun _ => true, fun _ => 5, fun _ => 9⟩

def childRoot : ChildRoot := ⟨1, 2, 3, 4⟩

def policy : AdminPolicy := ⟨1, [1, 2, 3], 2, ⟨1, 1, 1⟩, ⟨2, 2, 2⟩, 2, none, true⟩

def baseState : State :=
  { network := 1, height := 10, nowMs := 1000, committee := [1, 2, 3, 4], selection := 0, bindings := [],
    records := fun _ => none, containments := fun _ => none, childEntry := none, ordinary := true,
    childService := true, identity := some childRoot, foundation := true,
    admin := some ⟨childRoot, policy, 0⟩, taira := true, chain := 1, roster := [1, 2, 3, 4],
    boundary := none, receipts := fun _ => none }

def universalSet : ChangeSet := ⟨7, 1, .universal, 100, 3, 4, false, false, [], []⟩

/-- A plan relying on an earlier engine installation has only the genesis admission path. -/
theorem projected_engine_only_at_genesis :
    let staged := {crypto with projects := fun rule _ _ _ => rule == .met}
    let accepts := fun h => (enactGuards staged [] universalSet {baseState with height := h}).all Prod.fst
    accepts 1 = true ∧ accepts 2 = false := by
  decide +kernel

def childSet (id : Nat) : ChangeSet := ⟨id, 1, .dataspace 3, 100, 3, 4, false, false, [], []⟩

def scheduledRecord (cs : ChangeSet) : Record := ⟨cs, .scheduled, 0, 0, 0, ⟨1, 1, 1⟩, 2, []⟩

def withRecord (cs : ChangeSet) : World State :=
  ⟨emptyLedger, emptyAuthz, { baseState with
    records := fun i => if i = cs.id then some (scheduledRecord cs) else none }⟩

def attestation (root : Root) : Attestation := ⟨1, root, 7, 3, 4, 0, 200, 0, 2, 0⟩

theorem attest_succeeds :
    (attest crypto ⟨1⟩ (attestation .universal)).succeeds (withRecord universalSet) = true := by decide +kernel

witness "iroha.runtime.support.attest.v1" := attest_succeeds

theorem attestChild_succeeds :
    (attestChild crypto keys ⟨1⟩ (attestation (.dataspace 3))).succeeds
      { withRecord (childSet 7) with fam := { (withRecord (childSet 7)).fam with childEntry := some (attestTag, 9) } }
      = true := by decide +kernel

witness "iroha.runtime.child_admin.attest.v1" := attestChild_succeeds

/-! ## Child administrator certificates -/

def plan (a : Action) : Plan := ⟨childRoot, 1, 1, 0, 1, 50, a, true⟩
def cert (a : Action) : Cert := ⟨plan a, [⟨1, 0⟩, ⟨2, 0⟩], true⟩

/-- The sole signed instruction of the transaction is the authorization with fingerprint 5. -/
def authorizing (w : World State) : World State :=
  { w with fam := { w.fam with childEntry := some (authorizeTag, 5) } }

theorem schedule_succeeds :
    (scheduleChild crypto keys [] ⟨1⟩ (cert (.cancel 0)) (childSet 8) []).succeeds
      (authorizing ⟨emptyLedger, emptyAuthz, baseState⟩) = true := by decide +kernel

witness "iroha.runtime.child_admin.authorize.v1" / "Schedule" := schedule_succeeds

theorem cancel_succeeds :
    (cancelChild crypto keys [] ⟨1⟩ (cert (.cancel 0)) 7).succeeds (authorizing (withRecord (childSet 7))) = true := by
  decide +kernel

witness "iroha.runtime.child_admin.authorize.v1" / "Cancel" := cancel_succeeds

def nextPolicy : AdminPolicy := { policy with revision := 2 }

theorem rotate_succeeds :
    (rotateChild crypto keys [] ⟨1⟩ (cert (.cancel 0)) nextPolicy).succeeds
      (authorizing ⟨emptyLedger, emptyAuthz, baseState⟩) = true := by decide +kernel

witness "iroha.runtime.child_admin.authorize.v1" / "RotatePolicy" := rotate_succeeds

/-! ## Taira activations -/

def certificate : Certificate := ⟨5, { universalSet with id := 8 }, ⟨1, 1, 1⟩, 1, 1, 0, [1, 2, 3, 4], 5000, 0, ⟨5⟩⟩

def armed (kind : Activation) : World State :=
  ⟨emptyLedger, emptyAuthz, { baseState with boundary := some (kind, 5) }⟩

theorem ironwood_succeeds :
    (scheduleIronwood crypto [] ⟨1⟩ certificate).succeeds (armed .timeIronwood) = true := by decide +kernel

/-- A plan that requires the projected engine passes at genesis only. Child schedules
use the engine already committed, including when the height is one. -/
theorem projected_engine_for_ironwood_and_child :
    let planned := {crypto with projects := fun rule _ _ _ => rule == .met}
    let accepts := fun (height : Nat) =>
      let w := armed .timeIronwood
      (scheduleIronwood planned [] ⟨1⟩ certificate).succeeds {w with fam := {w.fam with height}}
    accepts 1 = true ∧ accepts 2 = false ∧
      (scheduleChild planned keys [] ⟨1⟩ (cert (.cancel 0)) (childSet 8) []).succeeds
        (authorizing ⟨emptyLedger, emptyAuthz, {baseState with height := 1}⟩) = false := by
  decide +kernel

witness "iroha.runtime.taira_time_ironwood.schedule.v1" := ironwood_succeeds

theorem readScope_succeeds :
    (scheduleReadScope crypto [] ⟨1⟩ certificate).succeeds (armed .readScope) = true := by decide +kernel

witness "iroha.runtime.taira_read_scope.schedule.v1" := readScope_succeeds

/-- The transaction starts without a marker. A valid plan for the registered proposer
arms its marker and the handler stores the schedule. -/
def bootstrapWorld : World State :=
  let s := { baseState with identity := none, globalScope := true, registeredAccount := (· == certificate.runtimeProposer) }
  ⟨emptyLedger, emptyAuthz, arm crypto .parliamentBootstrap certificate s⟩

theorem bootstrap_succeeds :
    (scheduleBootstrap crypto [] ⟨1⟩ certificate).succeeds bootstrapWorld = true := by decide +kernel

witness "iroha.runtime.taira_parliament_bootstrap.schedule.v1" := bootstrap_succeeds

/-- The original plan takes effect at 2,291. Other certificate checks remain abstract. -/
def historicalCertificate : Certificate :=
  { certificate with
    authorization := committed2536Authority
    plan := committed2536Plan
    notice := ⟨1, 1800000, 0⟩
    changeSet := { certificate.changeSet with effective := 2291 } }

def historicalSchedule (height : Nat) (context : Option SignedScheduleContext)
    (received : Certificate := historicalCertificate) : Bool :=
  let s := { baseState with
    identity := none
    globalScope := true
    height := height
    registeredAccount := (· == certificate.runtimeProposer)
    signedSchedule := context }
  (scheduleBootstrap crypto [] ⟨1⟩ received).succeeds
    ⟨emptyLedger, emptyAuthz, arm crypto .parliamentBootstrap received s⟩

theorem historical_schedule_exact :
    let ctx := committed2536Context
    historicalSchedule 2282 (some ctx) = true ∧
    historicalSchedule 2283 (some ctx) = false ∧
    historicalSchedule 2282 none = false ∧
    historicalSchedule 2282 (some { ctx with parent := 0 }) = false ∧
    historicalSchedule 2282 (some { ctx with block := 0 }) = false ∧
    historicalSchedule 2282 (some { ctx with intent := 0 }) = false ∧
    historicalSchedule 2282 (some { ctx with instruction := 0 }) = false ∧
    historicalSchedule 2282 (some ctx) { historicalCertificate with plan := 1 } = false := by
  decide +kernel

/-! ## Candidate admission with an original network receipt and a full support window -/

def candidatePlan : Candidate.Plan :=
  ⟨1, 1, { universalSet with named := [8], disables := true }, 7, ⟨3, 0, 0⟩, [1, 2, 3, 4], 5000⟩

def consent : Candidate.Consent := ⟨candidatePlan, [11, 12, 13, 14], 42⟩

def candidateChecks : Candidate.Checks :=
  { soleSigned := fun a _ => a == ⟨1⟩
    framed := fun signed => signed.frame == 42
    verifies := fun key p sig => p == candidatePlan && sig == key + 10
    draft := fun _ height digest =>
      if height == 100 && digest == 7 then some candidatePlan.changeSet else none
    projects := fun _ cs => cs == candidatePlan.changeSet }

def candidateWorld : World Candidate.Tables :=
  ⟨emptyLedger, emptyAuthz,
   { host := { baseState with identity := none, admin := none, taira := false, globalScope := true, selection := 3 }
     index := []
     covers := by simp [baseState]
     original := ⟨3, true, some ⟨1, true, true, true, true⟩⟩
     qualified := false
     activationNotice := ⟨1, 0, 0⟩
     disableNotice := candidatePlan.notice
     window := 12
     provenanceAllowsEmpty := true
     marker := none
     receipt := none }⟩

theorem candidate_succeeds :
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds candidateWorld = true := by
  decide +kernel

witness "iroha.runtime.parliament_candidate_activation.schedule.v1" := candidate_succeeds

theorem candidate_refuses_foreign_grant_permuted_signatures_and_changed_notice :
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds
      { candidateWorld with fam := { candidateWorld.fam with
        original := ⟨3, true, some ⟨2, true, true, true, true⟩⟩ } } = false ∧
    (Candidate.schedule candidateChecks ⟨1⟩ { consent with signatures := [12, 11, 13, 14] }).succeeds
      candidateWorld = false ∧
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds
      { candidateWorld with fam := { candidateWorld.fam with disableNotice := ⟨1, 0, 0⟩ } } = false := by
  decide +kernel

theorem candidate_requires_original_direct_grant_without_deployment_authority :
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds
      { candidateWorld with fam := { candidateWorld.fam with
        original := ⟨3, true, none⟩, opaqueGrant := some 1 } } = false ∧
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds
      { candidateWorld with fam := { candidateWorld.fam with
        original := ⟨3, true, some ⟨1, true, false, true, true⟩⟩ } } = false ∧
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds
      { candidateWorld with fam := { candidateWorld.fam with
        host := { candidateWorld.fam.host with taira := true } } } = false ∧
    (Candidate.schedule candidateChecks ⟨1⟩ consent).succeeds
      { candidateWorld with fam := { candidateWorld.fam with qualified := true } } = false := by
  decide +kernel

/-- Each keyed step is certified in a fresh, universal-scope signed overlay. -/
def keyedWorld (step : KeyedStep) : World State :=
  let s := { baseState with identity := none, globalScope := true }
  ⟨emptyLedger, emptyAuthz, arm crypto step.slot certificate s⟩

theorem keyedKernel_succeeds :
    (scheduleKeyed crypto [] .kernel ⟨1⟩ certificate).succeeds (keyedWorld .kernel) = true := by
  decide +kernel

theorem keyedProfile_succeeds :
    (scheduleKeyed crypto [] .profile ⟨1⟩ certificate).succeeds (keyedWorld .profile) = true := by
  decide +kernel

witness "iroha.runtime.taira_keyed_state.schedule.v1" := keyedKernel_succeeds

end Iroha.Isi.Witness.RuntimeChangeSet
