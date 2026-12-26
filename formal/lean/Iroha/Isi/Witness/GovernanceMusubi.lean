import Iroha.Core.Witness
import Iroha.Isi.Governance.MusubiPolicy

/-! Success witnesses of the four Musubi Parliament instructions and of the ministry agenda
submission. Decisions 1 to 4 are enacted at height 10 (a certificate of exactly one attempt), may run
from height 20 (enactment delay 5) and the chain is at height 25. -/

namespace Iroha.Isi.Witness.GovernanceMusubi
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Musubi

def m (n : Nat) : AccountId := ⟨n⟩

def codec : Codec := ⟨fun _ => 5, fun _ => true, fun _ => true, fun _ => true, fun _ _ => true,
  fun _ _ _ => true, 10⟩

def recoverAct : Action := .recover 3 [m 2] 4
def retargetAct : Action := .retarget 6 4 2
def takedownAct : Action := .takedown 8 1 2
def policyAct : Action := .policy 77 1

def proposal (x : Action) : Proposal := ⟨true, true, some x⟩

def decision (i : Nat) : Decision := ⟨i, 5, 10, 20⟩

def pkg : Package := ⟨[m 1], [m 1, m 2], 4, 0⟩

def state : State where
  height := 25
  minDelay := 5
  consumed := fun _ => none
  proposals := fun i =>
    if i = 1 then some (proposal recoverAct) else if i = 2 then some (proposal retargetAct)
    else if i = 3 then some (proposal takedownAct) else if i = 4 then some (proposal policyAct)
    else none
  history := fun _ => some [⟨true, some 10, some 10⟩]
  packages := fun p => if p = 3 ∨ p = 4 then some pkg else none
  members := fun k => if k.1 = 3 ∧ k.2 = m 1 then some ⟨true, 5, 4⟩
    else if k.1 = 3 ∧ k.2 = m 2 then some ⟨false, 5, 4⟩ else none
  accepted := fun _ => none
  pending := fun _ => []
  invites := fun _ => none
  aliases := fun a => if a = 6 then some ⟨3, 2, 0⟩ else none
  aliasHistory := fun _ => none
  releases := fun r => if r = 8 then some ⟨3, 1, true, 2⟩ else none
  rows := [(8, ⟨3, 1, true, true, 0⟩)]
  directory := fun _ => none
  index := 9
  policy := ⟨1, 50⟩

def w : World State := ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩,
  ⟨fun _ => [], fun _ => [], fun _ => none⟩, state⟩

/-- Ownership of package 3 passes from account 1 to account 2. -/
theorem recover_succeeds : (RecoverPackage.exec codec (decision 1) 3 [m 2] 4).succeeds w = true := by
  decide +kernel
witness "iroha.musubi.v1.parliament.package_recover" := recover_succeeds

/-- Alias 6 moves from package 3 to package 4. -/
theorem retarget_succeeds : (RetargetAlias.exec codec (decision 2) 6 4 2).succeeds w = true := by
  decide +kernel
witness "iroha.musubi.v1.parliament.alias_retarget" := retarget_succeeds

/-- Release 8 of package 3 is taken down. -/
theorem takedown_succeeds : (TakedownArtifact.exec codec (decision 3) 8 1 2).succeeds w = true := by
  decide +kernel
witness "iroha.musubi.v1.parliament.artifact_takedown" := takedown_succeeds

/-- The registry policy advances from revision 1 to revision 2. -/
theorem policy_succeeds : (SetRegistryPolicy.exec codec (decision 4) ⟨2, 77⟩ 1).succeeds w = true := by
  decide +kernel
witness "iroha.musubi.v1.parliament.registry_policy.set" := policy_succeeds

end Iroha.Isi.Witness.GovernanceMusubi
