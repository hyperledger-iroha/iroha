import Iroha.Isi.Witness.AccountRecoveryBase
import Iroha.Isi.Account.CodeAlias
import Iroha.Isi.Account.AliasAsset
import Iroha.Isi.Account.AliasBindings
import Iroha.Isi.Account.AliasPolicy
import Iroha.Isi.Account.AliasRent
import Iroha.Isi.Account.AliasPrimary
import Iroha.Isi.Witness.AssetNumBase

/-! Success witnesses of the alias instructions: contract alias binding, asset definition alias,
account alias rebinding, primary alias compare-and-set, auto-renewal configuration and lease
renewal. Alice owns the SNS record `alice@wonder.dsp` of data space 5 (`dsp`). The SNS directory's
canonical-label function is the constant `dsp` here, because `String.trimAscii` (applied to the
data space name by the forward lookup) does not reduce in the kernel; the witnesses only ever
look up `dsp`. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account Iroha.Isi.Account.ContractAlias

/-- `String.trimAscii` does not reduce in the kernel, so the (opaque) canonical-label function is
instantiated by the constant `dsp`; the model only ever applies it to the data space name `dsp`
in these witnesses. -/
def emptySns : Alias.Directory := {snsDirectory with rows := [], canonicalLabel := fun _ => some "dsp"}

def vaultName : ContractAlias.Name := ⟨"vault", none, "dsp"⟩

def contractAliasState : ContractAlias.State :=
  ⟨emptySns, fun a => if a = 7 then some ⟨5⟩ else none, fun a => if a = 7 then some 9 else none,
   fun _ => none, fun _ => none, fun _ => true, fun _ => true, fun _ _ => true, fun _ => .ok, false⟩

def contractAliasWorld : World ContractAlias.State :=
  ⟨ledger1, {emptyAuthz with direct := fun a => if a = alice then [⟨"CanManageAccountAlias", [0, 5]⟩] else []},
   contractAliasState⟩

theorem contract_alias_set_succeeds :
    (ContractAlias.exec alice 7 (some vaultName) none).succeeds contractAliasWorld = true := by
  decide +kernel

witness "iroha.contract.alias.set" := contract_alias_set_succeeds

/-! ### Asset definition alias -/

def assetAliasState : Alias.Asset.State :=
  ⟨emptySns, false,
   fun d => if d = ⟨30⟩ then some ⟨alice, "Gold", none⟩ else none, fun _ => none, fun _ => none,
   fun _ => some true, fun _ => true, fun _ => true, fun _ => none, fun _ => none⟩

def assetAliasWorld : World Alias.Asset.State :=
  ⟨ledger1, {emptyAuthz with direct := fun a => if a = alice then [⟨"CanManageAssetDefinitionAlias", [0, 5]⟩] else []},
   assetAliasState⟩

theorem asset_alias_set_succeeds :
    (Alias.Asset.exec alice ⟨30⟩ (some ⟨"Gold", none, "dsp"⟩) none).succeeds assetAliasWorld = true := by
  decide +kernel

witness "iroha.asset_definition.alias.set" := asset_alias_set_succeeds

/-! ### Account alias rebinding -/

/-- The SNS directory holding alice's alias record, with the constant canonical label. -/
def aliceSns : Alias.Directory := {snsDirectory with canonicalLabel := fun _ => some "dsp"}

def aliceTarget : Alias.Target := aliasTarget
def aliceLabel : Alias.Label := ⟨"alice", some "wonder", ⟨5⟩⟩

def noBindings : Alias.Bindings :=
  ⟨aliceSns, fun _ => none, fun k => if k = aliceLabel then some alice else none, fun _ => [],
   fun _ => none, fun _ => [], fun _ => none, fun _ => none, fun _ => [], fun _ => none,
   fun _ _ => false, fun _ => none, fun _ => false, fun _ => false, fun _ => [], fun _ => false,
   fun _ => false, fun _ _ => none, fun _ => false, fun _ _ => none, fun _ => none, fun _ => none⟩

def bobLedger : Ledger := {ledger1 with account := fun a => a = alice || a = ⟨2⟩}

def rebindWorld : World Alias.Bindings := ⟨bobLedger, emptyAuthz, noBindings⟩

theorem alias_rebind_succeeds :
    (Alias.Rebind.exec alice ⟨aliceLabel, "dsp"⟩ alice ⟨2⟩).succeeds rebindWorld = true := by
  decide +kernel

witness "iroha.account.alias.rebind" := alias_rebind_succeeds

/-! ### Auto-renewal configuration -/

def acceptAll : Alias.Automaton := ⟨0, fun _ _ => 0, fun _ => true⟩

def acctPolicy : Alias.Policy :=
  ⟨Alias.acct, "account-alias", 1, [⟨1, some acceptAll, 1, 5, 100, "xor", false, none⟩], true, 1, 5,
   "xor", ⟨3⟩, 30, 60, []⟩

def leasesState : Alias.Leases :=
  ⟨aliceSns, fun s => if s = Alias.acct then some (some acctPolicy) else none, fun _ => none,
   fun s => if s = "xor" then some ⟨40⟩ else none, fun _ => "xor", none, none, false⟩

def leasesWorld : World Alias.Leases := ⟨ledger1, emptyAuthz, leasesState⟩

/-- One-year renewals, policy version 1, paid in definition 40. -/
def renewConfig : Alias.Config := ⟨1, 1, ⟨40⟩, 1000, 1000, 5, 3⟩

theorem auto_renew_configure_succeeds :
    (Alias.Configure.exec alice aliceTarget 0 (some renewConfig)).succeeds leasesWorld = true := by
  decide +kernel

witness "iroha.alias.auto_renew.configure" := auto_renew_configure_succeeds

/-! ### Primary alias -/

/-- Alice (with no primary label) sets `alice@wonder.dsp`, which she owns, as her primary alias. -/
theorem alias_primary_succeeds :
    (Alias.Primary.exec alice alice none (some ⟨aliceLabel, "dsp"⟩)).succeeds rebindWorld = true := by
  decide +kernel

witness "iroha.account.alias.primary.compare_and_set" := alias_primary_succeeds

/-! ### Lease renewal -/

def rentPolicy : Alias.Policy :=
  ⟨Alias.acct, "account-alias", 1, [⟨0, some acceptAll, 1, 255, 100, "xor", false, none⟩], true, 1, 5,
   "xor", ⟨2⟩, 30, 60, []⟩

def rentLeases : Alias.Leases :=
  ⟨aliceSns, fun s => if s = Alias.acct then some (some rentPolicy) else none, fun _ => none,
   fun s => if s = "xor" then some ⟨10⟩ else none, fun _ => "xor", some ⟨10⟩, none, false⟩

def rentWorld : World Alias.Rent.State :=
  ⟨Iroha.Isi.Witness.Asset.ledger0, emptyAuthz,
   ⟨rentLeases, Iroha.Isi.Witness.Asset.num0, fun _ l => some l⟩⟩

/-- Extend alice's alias by exactly one year at the quoted price of 100 units of definition 10,
paid to the collector (bob). -/
theorem alias_lease_renew_succeeds :
    (Alias.Rent.exec alice aliceTarget 1000 (1000 + 31536000000) ⟨10, 1, ⟨10⟩, 100⟩).succeeds rentWorld
      = true := by
  decide +kernel

witness "iroha.alias.lease.renew" := alias_lease_renew_succeeds

end Iroha.Isi.Witness.Account
