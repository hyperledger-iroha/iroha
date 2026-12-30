import Iroha.Isi.Witness.PrivacySpartanMove
import Iroha.Isi.Privacy.WalletLoad

/-! Success witness of issuing a KAGEMUSHA load: account 3 loads 10 minor units into the reserve of
account 2 as the direct, first instruction of the signed transaction (call hash 7), at height 2, after
a valid global handshake parameter. -/

namespace Iroha.Isi.Witness.WalletLoad
open Iroha Iroha.Isi.Privacy Iroha.Isi.Privacy.Wallet Iroha.Isi.Privacy.Wallet.Load
open Iroha.Isi.Witness

def user : AccountId := ⟨3⟩
def userAsset : AssetKey := ⟨user, Wallet.definition, .global⟩

/-- Accounts 2 and 3 hold 100 units each. -/
def ledger : Ledger :=
  ⟨fun d => if d = Wallet.definition then some ⟨some 2⟩ else none,
    fun k => if k = Spartan.reserveAsset || k = userAsset then some (100 * 10 ^ 28) else none,
    fun d => if d = Wallet.definition then 200 * 10 ^ 28 else 0, fun _ => true⟩

def handshake : Handshake := ⟨true, 1, 1, 1, 4, 2, 1, 8, 4⟩

def material : Material :=
  { Spartan.unloadCrypto with
    indexedProducer := fun id => id == 18,
    quotes := ⟨fun _ => 1, fun _ _ => true⟩, decodeQuote := fun _ => none,
    decodeHandshake := fun _ => some handshake, rowsFrame := fun _ _ _ _ _ => some [1],
    eventDigest := fun _ => some 9 }

def wire : Wire := ⟨5, 41, 6, 0, 81, 10, none⟩

def numeric : Iroha.Isi.Asset.Numeric.State :=
  { Spartan.moveNumeric with
    maintenance := { Spartan.moveNumeric.maintenance with height := 2 } }

def base : Spartan.State :=
  { Spartan.moveState with
    tx := some 7, entrypoint := some 0, numeric := numeric,
    wallets := fun k => if k = (5, 41) then some (some ⟨6, .active, 99, 0⟩) else none }

def state : Load.State :=
  ⟨base, some ⟨user, 5, 7, 0, fun i => if i = 0 then some wire else none⟩, some 5, some 0, 0, 5, none,
    some [1], fun _ => none, []⟩

theorem load_succeeds : (exec material user wire).succeeds ⟨ledger, Spartan.authz, state⟩ = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "IssueLoad" := load_succeeds

/-- The indexed module has its own binding. Keep the same funded command,
then disable just its wallet interface without changing its ledger inputs. -/
def indexed (disabled : List Nat) : Load.State :=
  let selection := { Spartan.selection with
    bindings := [(.wallet, 4, 18)], active := [4, 18], disabled := disabled }
  { state with selected := selection }

theorem indexed_load_succeeds :
    (exec material user wire).succeeds ⟨ledger, Spartan.authz, indexed []⟩ = true := by
  decide +kernel

theorem indexed_load_requires_wallet_interface :
    (exec material user wire).succeeds ⟨ledger, Spartan.authz, indexed [4]⟩ = false := by
  decide +kernel

end Iroha.Isi.Witness.WalletLoad
