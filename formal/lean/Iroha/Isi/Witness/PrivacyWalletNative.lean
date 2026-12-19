import Iroha.Isi.Witness.PrivacyWalletPack
import Iroha.Isi.Witness.PrivacySpartan
import Iroha.Isi.Privacy.WalletNativeActivate
import Iroha.Isi.Privacy.WalletNativeClose

/-! Success witnesses of the native wallet lifecycle: activating a wallet with a verified bootstrap
package, and closing its loads with a retiring package. The mounted pack is the one of
`PrivacyWalletPack`; every receipt, control and proof verification accepts. -/

namespace Iroha.Isi.Witness.WalletNative
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Wallet Iroha.Isi.Privacy.Wallet.Native
open Iroha.Isi.Witness

def nativeCrypto : Native.Crypto :=
  { Spartan.crypto with
    nullifier := fun _ _ _ => 1, operationId := fun _ _ => 5, packageDigest := fun _ => 99,
    verifyReceipt := fun _ _ _ => true, controlSignature := fun _ _ => true,
    verifyProofs := fun _ _ _ => true }

def env : Environment :=
  { nativeCrypto with
    packCodec := Wallet.codec, quote := ⟨fun _ => 1, fun _ _ => true⟩, creditId := fun _ => 1,
    paymentId := fun _ _ _ _ => 1, feeFrame := fun _ _ => none, feeBinding := fun _ _ _ _ => none }

def pub (retiring : Bool) (burned pending : Nat) : Public := ⟨1, 5, 8, 51, retiring, 0, burned, pending⟩

def stepBytes : Nat := (Wallet.stepEntry).proofBytes
def lineageBytes : Nat := (Wallet.lineageEntry).proofBytes

/-- The bootstrap package of wallet 41: sequence 0, no lineage. -/
def bootstrapPackage : Package :=
  ⟨1, ⟨pub false 0 0, 6, 0, 0, 0, 7, .bootstrap 31 1⟩, none, List.replicate stepBytes 1, 1, 5, 6, 0, 3⟩

def control (close : Option Nat) : Native.Control := ⟨1, 5, 41, 6, 1, close, 99, 3⟩

def activation : Lifecycle :=
  ⟨1, Wallet.credential, [Wallet.certificate], control none, bootstrapPackage, some Wallet.asset⟩

def lineage : Lineage := ⟨pub false 0 4, 7, 41, 8, 0, 9, List.replicate lineageBytes 1⟩

/-- The retiring package (sequence 1, next load 3) closes the loads of wallet 41. -/
def retiringPackage : Package :=
  ⟨1, ⟨pub true 0 4, 6, 1, 3, 7, 8, .retiring⟩, some lineage, List.replicate stepBytes 1, 1, 5, 6, 0, 3⟩

def closing : Lifecycle :=
  ⟨1, Wallet.credential, [Wallet.certificate], control (some 3), retiringPackage, none⟩

def nativeState (wallets : Nat × Nat → Cell Record) : Native.State :=
  ⟨{ Spartan.start with
      wallets := wallets, programs := fun _ => none }, fun s => if s = 5 then some Wallet.original else none,
    fun _ => none⟩

def world (s : Native.State) : World Native.State := ⟨Wallet.ledger, Spartan.authz, s⟩

theorem activate_succeeds :
    (Activate.exec env false ⟨1⟩ 5 [1] (fun _ => some activation)).succeeds (world (nativeState fun _ => none)) = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "Activate" := activate_succeeds

def activeWallet : Nat × Nat → Cell Record := fun k => if k = (5, 41) then some (some ⟨6, .active, 99, 3⟩) else none

theorem close_succeeds :
    (Close.exec env false ⟨1⟩ 5 [1] (fun _ => some closing)).succeeds (world (nativeState activeWallet)) = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "CloseLoads" := close_succeeds

end Iroha.Isi.Witness.WalletNative
