import Iroha.Isi.Witness.PrivacyWalletBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Privacy.SpartanInstall
import Iroha.Isi.Privacy.SpartanActivate

/-! Success witnesses of the Spartan program installation and activation. The selected runtime binds the
four Spartan interfaces to one module; the registered reserve bucket of account 2 (the manager)
installs the signed program set of scheme 5, and a verified bootstrap package then activates wallet 41. -/

namespace Iroha.Isi.Witness.Spartan
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Spartan
open Iroha.Isi.Witness.Wallet (hashes state)
abbrev walletLedger := Iroha.Isi.Witness.Wallet.ledger

def selection : Selection :=
  ⟨[(.install, 1, 9), (.activate, 2, 9), (.unload, 3, 9), (.wallet, 4, 9)], [3, 9], [5], [], 0, 0, 0, [],
    (fun | 9 => some ⟨1, 2, 3, 4⟩
         | 19 => some ⟨11, 12, 13, 14⟩
         | _ => none),
    fun i => i == 9 || i == 19, some 5⟩

/-- A second ledger implementation uses its own four interface identities in the same catalog. -/
def otherSelection : Selection :=
  { selection with
    bindings := [(.install, 11, 19), (.activate, 12, 19), (.unload, 13, 19), (.wallet, 14, 19)]
    active := [13, 19] }

theorem both_compositions_select :
    selects selection .install = true ∧ selects otherSelection .install = true := by decide

theorem mismatched_interface_refused :
    selects { otherSelection with bindings :=
      [(.install, 11, 19), (.activate, 12, 19), (.unload, 3, 19), (.wallet, 14, 19)] } .install =
      false := by decide

theorem missing_composition_refused :
    selects { selection with composition := fun _ => none } .install = false := by decide

def crypto : Crypto :=
  ⟨hashes, fun _ => some 100, fun _ => 99, fun _ => 12, fun _ _ => some (3, 4), fun _ => 1, fun _ => 3,
    fun _ _ => true, fun i s _ => some (i.pin, s.relation), fun _ => some 77,
    fun _ _ _ => some ⟨41, 77, 3⟩, fun _ _ _ => none, fun _ _ => none, fun _ _ _ _ => none,
    fun _ _ _ _ _ _ => none⟩

def quota : WorldProofs.Quota := ⟨0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0⟩

def programSet : Install := ⟨5, 6, 99, [1], 3, [2]⟩

/-- The manager holds `CanManageKagemushaWallet` for the reserve's definition. -/
def authz : Authz :=
  ⟨fun a => if a = ⟨2⟩ then [management Wallet.registration] else [], fun _ => [], fun _ => none⟩

def start : State :=
  { state with
    selected := selection, chain := 4, blockHash0 := some 1, genesisBody := some 2, cache := [],
    cacheAvailable := true, originalPack := fun _ => false, programs := fun _ => none, quota := quota,
    payouts := fun _ => none, numeric := fillNumeric, headerHash := 0, entrypoint := none }

def world (s : State) : World State := ⟨walletLedger, authz, s⟩

theorem install_succeeds : (Spartan.install crypto ⟨2⟩ programSet).succeeds (world start) = true := by
  decide +kernel
witness "iroha.kagemusha.spartan.programs.install.v1" := install_succeeds

def installed : State := { start with programs := fun s => if s = 5 then some programSet else none }

theorem activate_succeeds :
    (Spartan.activate crypto ⟨2⟩ ⟨5, 6, 99, [1]⟩ 41).succeeds (world installed) = true := by decide +kernel
witness "iroha.kagemusha.spartan.activate.v1" := activate_succeeds

end Iroha.Isi.Witness.Spartan
