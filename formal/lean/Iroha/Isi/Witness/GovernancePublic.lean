import Iroha.Core.Witness
import Iroha.Isi.Governance.BallotCatalog
import Iroha.Isi.Governance.LockCatalog

/-! Success witnesses of the public governance instructions: citizenship bonds, plain ballots and
conviction updates, slashing and restitution of a conviction lock. Referendum 7 is a plain referendum
open from height 50 to 200 whose policy bonds asset 1 into escrow 91 and slashes into account 92; the
asset family admits every movement without maintenance charge (`kernel`). -/

namespace Iroha.Isi.Witness.GovernancePublic
open Iroha Iroha.Isi.Governance Iroha.Isi.Governance.Public

def alice : AccountId := ⟨1⟩
def bondEscrow : AccountId := ⟨91⟩
def receiver : AccountId := ⟨92⟩
def citizenEscrow : AccountId := ⟨90⟩
def asset : AssetDefId := ⟨1⟩

/-- Asset 1 with scale 28: a quantity is its own unit count. -/
def policy : Policy := ⟨asset, 28, bondEscrow, receiver, 10, 5, 4, 1, 1, 2⟩

def referendum (s : Public.Status) : Referendum := ⟨true, some policy, none, s, 50, 200⟩

def kernel : Kernel Unit := ⟨fun p _ _ _ _ src dst _ => some ⟨src, dst, [], p⟩⟩

def names : Names := ⟨fun _ => true, fun _ => none⟩

def custody : Custody := ⟨true, asset, bondEscrow, receiver⟩

def lock (amount slashed expiry duration : Nat) : Lock :=
  ⟨alice, amount, slashed, expiry, 1, duration, custody⟩

def key (a : AccountId) : AssetKey := ⟨a, asset, .global⟩

def ledger : Ledger :=
  ⟨fun _ => some ⟨none⟩,
   fun k => if k = key alice then some 500 else if k = key bondEscrow then some 300
     else if k = key receiver then some 50 else if k = key citizenEscrow then some 400 else none,
   fun _ => 0, fun _ => true⟩

def authz : Authz :=
  ⟨fun a => if a = alice then [canSubmitBallot 7, canSlash 7, canRestitute 7] else [],
   fun _ => [], fun _ => none⟩

def state : State Unit where
  height := 100
  genesis := false
  cfg := ⟨asset, citizenEscrow, 100, true, 10⟩
  citizens := [(alice, ⟨150, 10⟩)]
  retained := fun _ => false
  locks := []
  referenda := fun r => if r = 7 then some (referendum .proposed) else none
  slashes := fun _ => none
  sorafsActive := some false
  sorafsProposals := fun _ => false
  typedRows := fun _ => none
  inTrigger := false
  signed := false
  entry := none
  fastpq := true
  pol := ()

def w (s : State Unit) : World (State Unit) := ⟨ledger, authz, s⟩

/-- Alice bonds 150 (at least the 100 required) into the citizenship escrow. -/
theorem register_succeeds :
    (RegisterCitizen.exec kernel alice alice 150).succeeds (w { state with citizens := [] }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::RegisterCitizen" := register_succeeds

/-- Alice, bonded and without ballots, takes her bond back. -/
theorem unregister_succeeds : (UnregisterCitizen.exec kernel alice alice).succeeds (w state) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::UnregisterCitizen" := unregister_succeeds

/-- A first ballot of 50 for 100 blocks, direction 1, locks the bond for the rest of the window. -/
theorem cast_succeeds :
    (CastPlainBallot.exec kernel names alice ⟨7, alice, 50, 100, 1, 0⟩).succeeds (w state) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::CastPlainBallot" := cast_succeeds

/-- An existing position of 50 over 50 blocks is raised to 80 over 100 blocks. -/
theorem update_succeeds :
    (UpdatePlainConviction.exec kernel names alice ⟨7, alice, 80, 100, 1, 0⟩).succeeds
      (w { state with locks := [((7, alice), lock 50 0 150 50)]
                      referenda := fun r => if r = 7 then some (referendum .open) else none }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::UpdatePlainConviction" := update_succeeds

/-- 20 of alice's locked 50 are slashed to the receiver. -/
theorem slash_succeeds :
    (SlashGovernanceLock.exec kernel names alice 7 alice 20 1).succeeds
      (w { state with locks := [((7, alice), lock 50 0 150 50)] }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::SlashGovernanceLock" := slash_succeeds

/-- 10 of the 20 slashed units are restituted. -/
theorem restitute_succeeds :
    (RestituteGovernanceLock.exec kernel names alice 7 alice 10 2).succeeds
      (w { state with locks := [((7, alice), lock 30 20 150 50)]
                      slashes := fun x => if x = (7, alice) then some ⟨20, 0, 1, 90⟩ else none }) = true := by
  decide +kernel
witness "iroha.instruction.v1::governance::RestituteGovernanceLock" := restitute_succeeds

end Iroha.Isi.Witness.GovernancePublic
