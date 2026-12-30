import Iroha.Core.Witness
import Iroha.Isi.Nexus.FeeCatalog

/-! Success witnesses of the fee sponsor program lifecycle: creation, staging and activation of a
revision, pause, closing, and beneficiary enrollment. -/

namespace Iroha.Isi.Witness.NexusFeeProgram
open Iroha Iroha.Isi.Nexus Iroha.Isi.Nexus.Fee

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩
def usd : AssetDefId := ⟨3⟩

def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

/-- Alice and bob exist; the asset 3 is a defined unrestricted numeric asset. -/
def ledger : Ledger :=
  ⟨fun d => if d = usd then some ⟨none⟩ else none, fun _ => none, fun _ => 0,
   fun a => decide (a = alice ∨ a = bob)⟩

/-- The program `(alice, 1)` pays out to bob. -/
def pid : ProgramId := ⟨alice, 1⟩

def st : State :=
  { height := 100, genesis := false, dataspace := some ⟨4⟩, custody := none
    global := fun d => decide (d = usd), routeDefaults := [], wires := [5], contracts := fun _ => none
    axt := none, programs := [], revisions := [], enrollments := [], vaults := [], allocs := []
    executed := fun _ => 0, settled := fun _ => 0, counters := [], assetTables := 0 }

def prog (l : Lifecycle) : Program := ⟨pid, bob, l, none, none, none⟩

def mk (f : State) : World State := ⟨ledger, emptyAuthz, f⟩

/-- A new staged program. -/
theorem create_succeeds : (Create.exec alice (prog .staged)).succeeds (mk st) = true := by
  decide +kernel
witness "nexus::CreateFeeSponsorProgram" := create_succeeds

/-- Revision 1: one native allow rule and one nested budget. -/
def rev : Revision :=
  ⟨pid, 1, false, [⟨1, true, [.native 5 false true none]⟩], [⟨usd, 10, 100, 1000, 50, 0, 0⟩]⟩

theorem stage_succeeds : (Stage.exec alice rev).succeeds
    (mk { st with programs := [(pid, prog .staged)] }) = true := by decide +kernel
witness "nexus::StageFeeSponsorProgramRevision" := stage_succeeds

/-- Revision 1 is staged, funded with 1000 and bob is enrolled; it activates at the current height. -/
def stagedState : State :=
  { st with
    programs := [(pid, { prog .staged with staged := some 1 })]
    revisions := [((pid, 1), rev)]
    vaults := [((pid, usd), 1000)]
    enrollments := [((pid, bob), 90)] }

theorem activate_succeeds : (Activate.exec alice pid 1 100).succeeds (mk stagedState) = true := by
  decide +kernel
witness "nexus::ActivateFeeSponsorProgramRevision" := activate_succeeds

/-- An active program is paused. -/
theorem pause_succeeds : (Pause.exec alice pid).succeeds
    (mk { st with programs := [(pid, { prog .active with active := some 1 })] }) = true := by
  decide +kernel
witness "nexus::PauseFeeSponsorProgram" := pause_succeeds

/-- A paused program begins closing. -/
theorem beginClose_succeeds : (BeginClose.exec alice pid).succeeds
    (mk { st with programs := [(pid, prog .paused)] }) = true := by decide +kernel
witness "nexus::BeginCloseFeeSponsorProgram" := beginClose_succeeds

/-- A closing program without enrollments, vault balance or unsettled usage closes. -/
theorem close_succeeds : (Close.exec alice pid).succeeds
    (mk { st with programs := [(pid, prog .closing)] }) = true := by decide +kernel
witness "nexus::CloseFeeSponsorProgram" := close_succeeds

/-- Bob is enrolled in an active program. -/
theorem enroll_succeeds : (Enroll.exec alice pid bob).succeeds
    (mk { st with programs := [(pid, { prog .active with active := some 1 })] }) = true := by
  decide +kernel
witness "nexus::EnrollFeeSponsorBeneficiary" := enroll_succeeds

/-- Bob's enrollment is removed. -/
theorem unenroll_succeeds : (Unenroll.exec alice pid bob).succeeds
    (mk { st with programs := [(pid, { prog .active with active := some 1 })]
                  enrollments := [((pid, bob), 90)] }) = true := by decide +kernel
witness "nexus::UnenrollFeeSponsorBeneficiary" := unenroll_succeeds

end Iroha.Isi.Witness.NexusFeeProgram
