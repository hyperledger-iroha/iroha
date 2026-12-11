import Iroha.Isi.Witness.PrivacyWalletNative
import Iroha.Isi.Witness.PrivacySpartanMove
import Iroha.Isi.Privacy.WalletNativeUnload
import Iroha.Isi.Privacy.WalletNativeFee

/-! Success witnesses of the native wallet payouts: an unload of 10 minor units from the reserve of
account 2 to account 3 (`Unload`). The reserve and numeric state are those of `PrivacySpartanMove`. -/

namespace Iroha.Isi.Witness.WalletMove
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Wallet Iroha.Isi.Privacy.Wallet.Native
open Iroha.Isi.Witness

def moveCrypto : Native.Crypto :=
  { Spartan.unloadCrypto with
    nullifier := fun _ _ _ => 1, operationId := fun _ _ => 5, packageDigest := fun _ => 99,
    verifyReceipt := fun _ _ _ => true, controlSignature := fun _ _ => true,
    verifyProofs := fun _ _ _ => true }

def env : Environment :=
  { moveCrypto with
    packCodec := Wallet.codec, quote := ⟨fun _ => 1, fun _ _ => true⟩, creditId := fun _ => 1,
    paymentId := fun _ _ _ _ => 1, feeFrame := fun _ _ => none, feeBinding := fun _ _ _ _ => none }

def pub : Public := ⟨1, 5, 8, 51, false, 0, 0, 4⟩

def unloadPackage : Package :=
  ⟨1, ⟨pub, 6, 1, 3, 7, 8, .unload ⟨1, 0, 10, 0, 0⟩⟩, some WalletNative.lineage,
    List.replicate WalletNative.stepBytes 1, 1, 5, 6, 0, 3⟩

def claim : Unloading.Claim :=
  ⟨1, unloadPackage, Wallet.credential, [Wallet.certificate], ⟨3⟩, none⟩

def moveState : Native.State :=
  ⟨Spartan.moveState, fun s => if s = 5 then some Wallet.original else none, fun _ => none⟩

def moveWorld : World Native.State := ⟨Spartan.moveLedger, Spartan.authz, moveState⟩

theorem unload_succeeds :
    (Unloading.exec env false ⟨3⟩ 5 [1] (fun _ => some claim)).succeeds moveWorld = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "Unload" := unload_succeeds

/-! ## Fee claim

A payment of 100 units from a payer wallet (49) to the receiver wallet (48) carries the fee 5 fixed by
the receiver's signed schedule (fixed fee 5, no rate). The receiver's retained request and the payer's
retained credential are in the ledger; account 4 relays the claim and the fee is paid to the schedule's
beneficiary. Wallet identifiers depend on the payment key so that the two wallets differ. -/

def feeHashes : Wallet.Hashes := { Wallet.hashes with wallet := fun _ _ key _ => 40 + key }

def receiverCredential : Credential := { Wallet.credential with wallet := 48 }
def payerCredential : Credential := { Wallet.credential with wallet := 49, paymentKey := 9, account := 78 }

def issuerCertificate : Certificate := Wallet.certificate
def signerCertificate : Certificate := ⟨1, 5, 1, 7, 22, 3⟩

def schedule : FeeSchedule := ⟨1, 5, 6, 7, 77, 0, 5, 0, 100, false, 22, 3⟩

/-- The receiver's signed terms: 100 units, fee 5 under `schedule`. -/
def retainedRequest : Request :=
  ⟨1, 5, 6, 0, 0, 0, 48, 77, 51, 100, 61, 5, 0, 0, 1, 71, 1, receiverCredential, some schedule,
    [issuerCertificate, signerCertificate], 3⟩

def send : Send := ⟨1, 48, 0, 100, 5, 81, 5, 9⟩

def feePackage : Package :=
  ⟨1, ⟨pub, 6, 1, 3, 7, 8, .send send⟩, some { WalletNative.lineage with wallet := 49, paymentKey := 9 },
    List.replicate WalletNative.stepBytes 1, 1, 5, 6, 0, 3⟩

def paymentRequest : Fees.PaymentRequest := ⟨78, 77, 51, 61, 0, 0, 1, 71, 1, 3⟩

def feeClaim : Fees.Claim := ⟨1, 1, paymentRequest, feePackage, ⟨4⟩⟩

def feeEnv : Environment :=
  { env with
    toHashes := feeHashes, feeFrame := fun _ _ => some [1], feeBinding := fun _ _ _ _ => some [1, 2] }

def feeState : Native.State :=
  ⟨{ Spartan.moveState with
      requests := fun k => if k = (5, 81) then some (some retainedRequest) else none
      credentials := fun k => if k = (5, 51) then some (some (payerCredential, [issuerCertificate])) else none },
    fun s => if s = 5 then some Wallet.original else none, fun _ => none⟩

def feeWorld : World Native.State := ⟨Spartan.moveLedger, Spartan.authz, feeState⟩

theorem claim_succeeds :
    (Fees.exec feeEnv false ⟨4⟩ 5 [1] (fun _ => some feeClaim)).succeeds feeWorld = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "ClaimFee" := claim_succeeds

end Iroha.Isi.Witness.WalletMove
