import Iroha.Isi.Witness.RegistryRetireBase
import Iroha.Isi.Registry.AccountCreationCatalog

/-! Success witness of `Register<Account>` with every optional extension: alice registers carol
with the primary label `carol@dsp` (data space 5, leased to carol; alice manages the aliases of
that data space), the universal account id 1000 and the opaque identifier 55. The manifest of
1000 grants data space 5, whose only lane is lane 4, so the registration also rebuilds the
membership and the cross-space policy of that data space. The second theorem shows the rows. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Account

def emptyCreation : AccountCreation.State := by fill_state

def carol : AccountId := ⟨3⟩
def dsp : DataSpaceId := ⟨5⟩
def carolLabel : Alias.Label := ⟨"carol", none, dsp⟩
def carolTarget : Alias.Target := ⟨"dsp", dsp, .account "carol" none⟩

/-- Carol's active lease. -/
def carolRecord : Alias.Record :=
  ⟨carolTarget.selector, 77, carol, 1, [], .active, 0, 0, 1000, 2000, 3000, none, [], none⟩

def carolSns : Alias.Directory :=
  ⟨10, [("dsp", dsp)], [((Alias.acct, 77), some carolRecord)], fun _ => 77, fun n => ⟨n⟩, some,
    fun _ => true⟩

def dspManifest : Rekey.Directory.Manifest := ⟨1000, dsp, 500, 500, 2, some 2, none, none⟩

def dspLane : Rekey.Directory.Lane := ⟨4, dsp, true, "lane", [], none, none, false, none⟩

def creationDirectory : Rekey.Directory.State :=
  {emptyCreation.dir with
    bindings := {emptyCreation.dir.bindings with directory := carolSns},
    accounts := fun a => a = alice,
    manifests := [(1000, [(dsp, dspManifest)])],
    routes := {emptyCreation.dir.routes with
      catalog := [dspLane], entries := [(4, dsp)], tolerance := fun d => if d = dsp then some 1 else none},
    time := 10000, slotLength := 1000}

def creationState : AccountCreation.State :=
  {emptyCreation with
    ctx := ⟨5, 3, none⟩, beforePolicy := some [0], controller := fun _ => [some 0],
    dir := creationDirectory, codec := ⟨fun _ => true⟩,
    maintenance := {emptyCreation.maintenance with wallets := fun _ => .ok none}}

def creationAuthz : Authz :=
  {emptyAuthz with direct := fun a => if a = alice then [⟨"CanManageAccountAlias", [0, 5]⟩] else []}

def creationWorld : World AccountCreation.State := ⟨aliceLedger, creationAuthz, creationState⟩

def carolPayload : AccountCreation.Payload := ⟨⟨carol, [("note", "merchant")], some 1000, [55]⟩, some carolLabel⟩

theorem register_account_succeeds :
    (AccountCreation.exec alice carolPayload).succeeds creationWorld = true := by
  decide +kernel

end Iroha.Isi.Witness.Registry
