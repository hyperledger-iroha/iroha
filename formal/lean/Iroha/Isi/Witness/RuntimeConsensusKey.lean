import Iroha.Core.Witness
import Iroha.Isi.Runtime.ConsensusKeyCatalog

/-! Success witnesses of the consensus-key lifecycle: registering, rotating and disabling a validator
key, and registering a committee peer with its proof of possession. Account 1 holds both management
permissions; every key is a BLS key whose proof of possession verifies. -/

namespace Iroha.Isi.Witness.RuntimeConsensusKey
open Iroha.Isi.Runtime Iroha.Isi.Runtime.ConsensusKeys

def crypto : Crypto :=
  ⟨fun _ => some .blsNormal, fun _ _ => true, fun _ _ => false, fun n => ⟨.committee, n⟩,
    fun n => ⟨.validator, n⟩⟩

def previousKey : Key := ⟨⟨.validator, 1⟩, 42, some [1], 50, none, none, .active⟩

def base (keys : KeyId → Option Key) (byPk : Nat → Option (List KeyId)) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun a => a == ⟨1⟩⟩,
    ⟨fun a => if a = ⟨1⟩ then [manage, managePeers] else [], fun _ => [], fun _ => none⟩,
    ⟨100, false, 10, 5, [.blsNormal], 1, [], [], keys, byPk⟩⟩

def empty : World State := base (fun _ => none) (fun _ => none)

/-- One active validator key 1 (public key 42) is registered. -/
def withPrevious : World State :=
  base (fun i => if i = previousKey.id then some previousKey else none)
    (fun p => if p = 42 then some [previousKey.id] else none)

def fresh : Key := ⟨⟨.validator, 2⟩, 43, some [1], 200, none, none, .pending⟩

theorem register_succeeds : (register crypto ⟨1⟩ fresh.id fresh).succeeds empty = true := by decide +kernel

witness "consensus::RegisterConsensusKey" := register_succeeds

theorem rotate_succeeds :
    (rotate crypto ⟨1⟩ fresh.id { fresh with replaces := some previousKey.id }).succeeds withPrevious = true := by
  decide +kernel

witness "consensus::RotateConsensusKey" := rotate_succeeds

theorem disable_succeeds : (disable ⟨1⟩ previousKey.id).succeeds withPrevious = true := by decide +kernel

witness "consensus::DisableConsensusKey" := disable_succeeds

/-- Peer 50 is new; its committee key activates after the lead of 10 blocks. -/
theorem registerCommittee_succeeds :
    (registerCommittee crypto ⟨1⟩ ⟨50, [1], none⟩).succeeds empty = true := by decide +kernel

witness "iroha.peer.committee.register_with_pop" := registerCommittee_succeeds

end Iroha.Isi.Witness.RuntimeConsensusKey
