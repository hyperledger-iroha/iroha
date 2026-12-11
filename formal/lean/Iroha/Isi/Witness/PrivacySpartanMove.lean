import Iroha.Isi.Witness.PrivacySpartan
import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Privacy.SpartanUnload

/-! Numeric state of the KAGEMUSHA payout witnesses: the neutral numeric asset state of the asset
witnesses with account 2 as the registered reserve of the wallet definition (holding 100 units, scale 2),
and the Spartan unload of 10 minor units to account 3. -/

namespace Iroha.Isi.Witness.Spartan
open Iroha Iroha.Isi.Privacy Iroha.Isi.Privacy.Spartan
open Iroha.Isi.Witness.Wallet (definition registration)

def reserveAsset : AssetKey := ⟨⟨2⟩, definition, .global⟩

/-- Account 2 holds 100 units of the wallet definition. -/
def moveLedger : Ledger :=
  ⟨fun d => if d = definition then some ⟨some 2⟩ else none,
    fun k => if k = reserveAsset then some (100 * 10 ^ 28) else none,
    fun d => if d = definition then 100 * 10 ^ 28 else 0, fun _ => true⟩

def moveNumeric : Iroha.Isi.Asset.Numeric.State :=
  { Iroha.Isi.Witness.Asset.num0 with
    maintenance := { Iroha.Isi.Witness.Asset.maint0 with
      controls := { Iroha.Isi.Witness.Asset.ctl0 with owner := fun _ => some ⟨2⟩ } }
    custody := { Iroha.Isi.Witness.Asset.custody0 with
      kagemushaIndex := fun k => .ok (if k = reserveAsset then some (5, 6) else none)
      kagemushaRegistrations := fun i => .ok (if i = (5, 6) then some reserveAsset else none) } }

def unloadCrypto : Crypto :=
  { crypto with
    unloadProof := fun _ _ _ => some ⟨8, 9, 10, ⟨3⟩, none⟩, payoutFrame := fun _ _ => some [1],
    movementBinding := fun _ _ _ _ => some [1, 2] }

def moveState : State := { installed with numeric := moveNumeric }

def moveWorld : World State := ⟨moveLedger, authz, moveState⟩

theorem unload_succeeds : (Spartan.unload unloadCrypto ⟨3⟩ ⟨5, 6, 99, [1]⟩).succeeds moveWorld = true := by
  decide +kernel

witness "iroha.kagemusha.spartan.unload.v1" := unload_succeeds

end Iroha.Isi.Witness.Spartan
