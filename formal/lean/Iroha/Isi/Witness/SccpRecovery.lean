import Iroha.Isi.Governance.SccpRecovery
import Iroha.Isi.Witness.SccpValue

/-! Success witnesses for a voluntary debit and an original handoff with destination clock skew. -/

namespace Iroha.Isi.Witness.SccpRecovery
open Iroha Iroha.Isi.Governance.Sccp Iroha.Isi.Witness.SccpValue

def quarantine : State Unit :=
  { s0 with
    routes := [(1, ⟨escrow, 0, [(0, { rev0 with activation := .inboundOnly, quarantine := true })]⟩)]
    recon := fun k => if k = (1, 0) then some ⟨2000, 0, none, 0⟩ else none
    inbound := fun i => if i = 77 then some ⟨1, 0, 25, 31, 32, 0, .pending .held⟩ else none
    pendingIn := fun k => if k = (1, 0) then 1 else 0
    pendingFace := fun k => if k = (1, 0) then 25 else 0
    unlock := fun i => if i = 77 then some 1060 else none }

def cut : Fund.Cut :=
  ⟨true, fun k => if k = (1, 0) then some 12 else none,
   fun k => if k = (1, 0) then some 900 else none, fun k => if k = (1, 0) then 25 else 0⟩

/-- The signer's five units fill the whole shortfall of a twenty-five unit claim. -/
theorem funding_succeeds :
    (Fund.exec e cut alice ⟨1, 0, 12, 900, 20, 5⟩).succeeds (w quarantine) = true := by
  decide +kernel
witness "iroha.sccp.fund_reconciliation.v1" := funding_succeeds

def handoff : Rotation.Proof :=
  ⟨(1, 0), ⟨111, 8, 1, 24, 27, 5000, 1209600000, true, true, 2⟩, 6, none, 40⟩

def rotationState : Rotation.Store where
  selected := true
  globalParent := true
  network := 111
  current := 2
  route := fun k => if k = (1, 0) then
    some ⟨⟨1, 1, 24, 1209600000⟩, 2, { rev0 with activation := .staged, liability := 0 }⟩ else none
  height := 10
  client := fun _ => ⟨2, some false, 10⟩
  proven := fun k => if k = (1, 0) then some (1, ⟨2, 9, 27, 1209604000⟩) else none
  lc := 1
  generation := fun g => if g = 2 then some ⟨2, 9, 27, 5000, 1209600000, .keyChange⟩ else none
  anchor := fun h _ => if h = 8 then some 33 else none
  result := fun x body => x.nextRoot + body
  checkpoint := fun x => x.rest + x.height
  verified := fun lc n revision proof => if lc = 1 ∧ n = 1 ∧ revision = 2 ∧ proof = 40 then
    some ⟨9, 10, 4000, ⟨2, 9, 27, 1209604000⟩, 2⟩ else none

/-- A staged deployment reauthenticates the reviewed generation under the replacement
client. The earlier source clock fixes the pin deadline. -/
theorem rotation_succeeds :
    (Rotation.exec alice handoff).succeeds ⟨(w s0).ledger, (w s0).authz, rotationState⟩ = true := by
  decide +kernel
witness "iroha.sccp.prove_rotation.v1" := rotation_succeeds

/-- An installation at the outgoing pin's deadline is live. A different
root or the first millisecond after expiry invalidates the same pair. -/
example : [⟨1, 1, 24, 4000⟩, ⟨1, 1, 25, 4000⟩, ⟨1, 1, 24, 3999⟩].map
    (fun (pin : Rotation.Pin) =>
      (Rotation.exec alice handoff).succeeds
        ⟨(w s0).ledger, (w s0).authz,
          { rotationState with proven := fun _ => some (2, pin) }⟩) = [true, false, false] := by
  decide +kernel

/-- Matching coordinates on a resynchronization cannot authenticate a handoff. -/
example : (Rotation.exec alice handoff).succeeds
    ⟨(w s0).ledger, (w s0).authz,
      { rotationState with generation := fun _ => some ⟨2, 9, 27, 5000, 1209600000, .resync⟩ }⟩ = false := by
  decide +kernel

/-- A key change cannot be relabelled as a heartbeat. -/
example : (Rotation.exec alice handoff).succeeds
    ⟨(w s0).ledger, (w s0).authz,
      { rotationState with generation := fun _ => some ⟨2, 9, 27, 5000, 1209600000, .heartbeat⟩ }⟩ = false := by
  decide +kernel

/-- The same proof cannot be stamped with a revision before the verifier's first
height, during a freeze, with no client, or with the absent revision zero. -/
example : [⟨2, some false, 11⟩, ⟨2, some true, 10⟩, ⟨2, none, 0⟩, ⟨0, some false, 0⟩].all
    (fun (c : ProgressClient) =>
      !(Rotation.exec alice handoff).succeeds
        ⟨(w s0).ledger, (w s0).authz, { rotationState with client := fun _ => c }⟩) = true := by
  decide +kernel

end Iroha.Isi.Witness.SccpRecovery
