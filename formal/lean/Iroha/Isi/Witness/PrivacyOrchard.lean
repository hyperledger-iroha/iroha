import Iroha.Isi.Witness.PrivacySubmissionBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Privacy.OrchardInstructions

/-! Success witnesses of the Orchard and Ironwood action submissions: a pool at epoch 1 with an empty
frontier receives one shielded action (a fresh nullifier is spent and one commitment is appended).
The action has no public leg (direction none, amount 0), so no reserve moves; the bridge state is
inert. -/

namespace Iroha.Isi.Witness.PrivacyOrchard
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Orchard Iroha.Isi.Witness.Privacy

def hashes : Orchard.Hashes := ⟨2, fun l a b => a + b + l + 3, fun _ => true, fun _ _ => some 7⟩

def emptyRoot : Nat := empty hashes 32

def reserve : AssetKey := ⟨⟨2⟩, ⟨3⟩, .global⟩

def row : Pools.StateRow := ⟨7, reserve, 1, emptyRoot, 0, none, []⟩

def tablesFor (k : Pools.Kind) : Tables :=
  let entry : Entry := ⟨1, emptyRoot, .bootstrap 7 9⟩
  ⟨fun g => if g = group k 1 then some row else none, fun g => if g = group k 1 then [entry] else [],
    fun g => if g = group k 1 then some ⟨entry, none, 1⟩ else none, fun _ _ => none⟩

def action : Action :=
  ⟨5, 6, 8, 9, List.replicate 580 1, List.replicate 80 1, 3⟩

def statement : Statement := ⟨⟨3⟩, .global, 1, emptyRoot, 1, [action], none, 0, 100⟩

def native : Native :=
  ⟨submissionCrypto, hashes, fun _ => some 4, fun _ => true, fun _ _ _ _ => true⟩

def stateFor (k : Pools.Kind) : State :=
  ⟨submissionState, tablesFor k,
    ⟨fillNumeric, ⟨fun _ => none⟩,
      ⟨none, none, fun _ => false, fun _ => none, fun _ => none, fun _ => none, fun _ => none⟩,
      fun _ _ => none, fun _ _ _ => none⟩⟩

def worldFor (k : Pools.Kind) : World State :=
  ⟨⟨fun d => if d = ⟨3⟩ then some ⟨none⟩ else none, fun _ => none, fun _ => 0, fun a => a == ⟨2⟩⟩, govAuthz,
    stateFor k⟩

theorem orchard_succeeds :
    (OrchardWire.run native gov (envelope .orchard statement)).succeeds (worldFor .orchard) = true := by
  decide +kernel
witness "iroha.privacy.submit_proof.v1" / "OrchardActions" := orchard_succeeds

theorem ironwood_succeeds :
    (IronwoodWire.run native gov (envelope .ironwood statement)).succeeds (worldFor .ironwood) = true := by
  decide +kernel
witness "iroha.privacy.submit_ironwood_proof.v1" := ironwood_succeeds

end Iroha.Isi.Witness.PrivacyOrchard
