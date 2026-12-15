import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.Peer

/-! Success witnesses of peer registration and removal. Alice holds `CanManagePeers`; height 5 is
past genesis. Registration of peer 100 (BLS-normal algorithm 1, valid proof of possession) takes
the earliest activation height 7 (lead time 2) and leaves the key pending; removal deregisters the
registered peer 100, which is neither on the roster nor bound to a validator row. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Peer

def peerCrypto : Crypto := ⟨fun _ => some 1, 1, 2, fun _ _ => true, fun p => p⟩

def peerAuthz : Authz := {emptyAuthz with direct := fun a => if a = alice then [manage] else []}

def peerState : Iroha.Isi.Registry.Peer.State :=
  ⟨5, [1, 2], [], [], 1, 2, [1], [], fun _ => none, fun _ => none⟩

def peerWorld : World Iroha.Isi.Registry.Peer.State := ⟨aliceLedger, peerAuthz, peerState⟩

theorem register_peer_succeeds :
    (register peerCrypto alice ⟨100, [1, 2, 3], none, none⟩).succeeds peerWorld = true := by
  decide +kernel

/-- An ML-DSA peer can register with BLS batching disabled only under a permitting policy. -/
theorem register_pq_peer_succeeds :
    let pq := {peerCrypto with algorithm := fun _ => some 2}
    let req := register pq alice ⟨100, [1, 2, 3], none, none⟩
    let state := {peerState with batchCap := 0, allowedAlgorithms := [2]}
    req.succeeds {peerWorld with fam := state} = true ∧
    req.succeeds peerWorld = false ∧
    (register {pq with verify := fun _ _ => false} alice ⟨100, [1, 2, 3], none, none⟩).succeeds
      {peerWorld with fam := state} = false := by
  decide +kernel

/-- Peer 100 is already registered with a pending key. -/
def peerWorld2 : World Iroha.Isi.Registry.Peer.State :=
  {peerWorld with fam := {peerState with
    peers := [100], keys := fun j => if j = 100 then some ⟨100, 100, some [1, 2, 3], 7, none, none, .pending⟩ else none,
    byPk := fun p => if p = 100 then some [100] else none}}

theorem unregister_peer_succeeds : (unregister peerCrypto alice 100).succeeds peerWorld2 = true := by
  decide +kernel

witness "iroha.register" / "Peer" := register_peer_succeeds
witness "iroha.unregister" / "Peer" := unregister_peer_succeeds

end Iroha.Isi.Witness.Registry
