import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MetadataAccountSet

/-! Success witness of account metadata setting through the retail-aware handler: an ordinary
key (not the retail enrollment key) written by the account itself. The retail tables are inert on
this path and are given neutral values. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Metadata Iroha.Isi.Registry.Metadata.Retail

def noTreeCodec : TreeCodec :=
  ⟨0, fun _ _ => 0, fun _ => 0, fun _ => none, fun _ => false, fun _ => false⟩

def retailCodec : Codec :=
  ⟨⟨fun _ => alice, fun _ => none⟩, noTreeCodec, fun _ _ => none, fun _ => none,
   fun _ => none, fun _ => 0, false, fun _ => false, fun _ => false⟩

def retailTables : Tables :=
  ⟨0, 0, retailCodec, fun _ => none, fun _ => none, none, fun _ => false, fun _ => .absent, .absent,
   fun _ => .absent, fun _ => .absent, fun _ => .absent, ⟨.absent, fun _ => .absent⟩,
   ⟨none, fun _ => false, fun _ => 0⟩⟩

def retailAcctWorld : World Retail.State :=
  ⟨aliceLedger, emptyAuthz, ⟨⟨⟨5, 3, none⟩, fun _ _ => none⟩, retailTables⟩⟩

theorem set_account_key_succeeds :
    (Retail.exec alice alice "memo" "\"new\"").succeeds retailAcctWorld = true := by decide +kernel

witness "iroha.set_key_value" / "Account" := set_account_key_succeeds

end Iroha.Isi.Witness.Registry
