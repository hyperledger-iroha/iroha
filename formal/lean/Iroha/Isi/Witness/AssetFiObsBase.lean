import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Asset.FiContext
import Iroha.Isi.Asset.FiTransfer

/-! Success witnesses of the FI observation instructions (context assertions, historical receipt
assertion) and of the escrow read-scope initializer. The observation world has alice as owner of
the global definition 10 (incarnation 3), bob as FI, and the complete eligibility, attestation,
binding, policy and link rows of alice's wallet; block 2 has hash 99 and the chain is at height 5. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Fi

def oElig : Eligibility := ⟨def1, bob, 1, true⟩
def oAtt : Attestation := ⟨def1, alice, bob, 5, 1, true⟩
def oLink : Link := ⟨⟨def1, alice, bob, 5, 1, true⟩, 1, 1, none, false, false⟩
def oPolicy : Fi.Policy := ⟨def1, 7, 1, [alice], none, false, none, none⟩
def oOff : Offramp := ⟨def1, alice, 5, 1, 1⟩

def oReceipt : Receipt :=
  ⟨3, 0, 7, 9, oOff, alice, none, oElig, oAtt, oLink, 7, 1, 21, 4, 5, 0⟩

def obs : Fi.Observation :=
  {fi0 with
    incarnation := fun d => if d = def1 then some 3 else none,
    ceiling := 1000, wordMax := 2 ^ 64, height := 5,
    blockHashes := fun h => if h = 2 then some 99 else none,
    fi := fun k => if k = (def1, bob) then some ⟨8, some oElig⟩ else none,
    att := fun k => if k = oAtt.key then some ⟨8, some oAtt⟩ else none,
    links := fun k => if k = (def1, alice) then some ⟨8, some oLink⟩ else none,
    binding := fun k => if k = (def1, alice) then some ⟨8, some ⟨def1, alice, 7⟩⟩ else none,
    policy := fun k => if k = (def1, 7) then some ⟨8, some oPolicy⟩ else none,
    receipts := fun k => if k = (def1, alice, 7, 0) then some ⟨8, some oReceipt⟩ else none,
    receiptSize := fun _ => some 8, receiptHash := fun _ => some 33, targetSize := fun _ => some 8,
    snapshotSize := fun _ => some 8, snapshotHash := fun _ => some 55,
    accountSize := fun _ => some 8, accountCopies := fun _ => true,
    instructionHash := fun _ => some 9,
    anchorSize := fun _ => some 8, scopeKeyEncodes := fun _ => true,
    escrows := [⟨1, 1, def1, bob, 10⟩]}

def obsWorld : World Fi.Observation := ⟨ledger0, emptyAuthz, obs⟩

def oFloor : Floor := ⟨1, 2, 3, 99⟩
def oCurrent : Current := ⟨oFloor, 3, 7, 55⟩

end Iroha.Isi.Witness.Asset
