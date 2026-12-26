import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Witness.RegistryMetadata
import Iroha.Isi.Registry.PermissionMutations

/-! Base world of the permission and role witnesses: alice holds `CanSetParameters` and
`CanManageRoles` directly and may therefore delegate the first and manage roles; bob is a second
existing account; role 1 holds `CanSetParameters`. Everything else the permission rules read
(contract context, state-read definitions, aliases, fee registry, SoraFS gateway) is neutral. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Permissions Iroha.Isi.Finance.Oracle

deriving instance Inhabited for Fee.State
deriving instance Inhabited for Iroha.Isi.Registry.LifecycleNamespace.Directory
deriving instance Inhabited for Iroha.Isi.Registry.Controller.AuthorityState
deriving instance Inhabited for Names
deriving instance Inhabited for Reads
deriving instance Inhabited for Gateway.Store
deriving instance Inhabited for Tables

def bob : AccountId := ⟨2⟩

def feeCodec : Fee.Codec :=
  ⟨fun _ => none, fun _ => none, fun _ => none,
   ⟨fun _ _ => default, fun _ => default, fun _ _ _ => default, fun _ _ => default,
    fun _ _ => default, fun _ _ _ _ => default, fun _ _ _ _ => default,
    fun _ _ _ _ _ _ _ => default⟩,
   fun _ => none, fun _ => default, fun _ => none, fun _ => none, fun _ => default,
   fun _ => default, fun _ => none, fun _ => none, fun _ _ _ => none, fun _ _ => none⟩

def permSpecial : Special :=
  ⟨dir0, trigState, [], none, fun _ _ => ⟨"", []⟩, ⟨fun _ => none, fun _ => none, fun _ => alice⟩,
   fun _ => none, fun _ => none, fun _ => none, fun _ => none, 0, fun _ => "", fun _ => none,
   fun _ => false, fun _ => none, [], [], 0, 1, none, fun _ => none, fun _ => none, fun _ => none⟩

def permState : Iroha.Isi.Registry.Permissions.State :=
  {toTables := ⟨fun _ => false, fun _ _ => none, fun _ => none⟩,
   special := permSpecial, names := default, reads := default, gateway := default,
   fee := ⟨default, feeCodec, ⟨none, fun _ => false, fun _ => 0⟩⟩,
   height := 5, committedHashes := 3,
   domainOwner := fun _ => none, definitionOwner := fun _ => none, nftOwner := fun _ => none,
   aliasOwner := fun _ => none, roleName := fun _ => "operators",
   sorafsProfile := some none, sorafsClosure := 0, serviceExists := fun _ => false,
   declared := fun _ => false}

def setParams : Perm := ⟨"CanSetParameters", []⟩
def manageRoles : Perm := ⟨"CanManageRoles", []⟩

def permAuthz : Authz :=
  ⟨fun a => if a = alice then [setParams, manageRoles] else [], fun _ => [],
   fun r => if r = ⟨1⟩ then some [setParams] else none⟩

def permLedger : Ledger := {aliceLedger with account := fun a => a = alice || a = bob}

def permWorld : World Iroha.Isi.Registry.Permissions.State := ⟨permLedger, permAuthz, permState⟩

end Iroha.Isi.Witness.Registry
