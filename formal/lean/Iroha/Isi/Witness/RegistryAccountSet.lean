import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MetadataAccountSet

/-! An ordinary account metadata write and a governed poll registration. Both use the
account itself as authority and leave the retail tables untouched. -/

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
  ⟨aliceLedger, emptyAuthz, ⟨⟨⟨5, 3, none⟩, fun _ _ => none⟩, retailTables, ApplicationPoll.inactive⟩⟩

theorem set_account_key_succeeds :
    (Retail.exec alice alice "memo" "\"new\"").succeeds retailAcctWorld = true := by decide +kernel

witness "iroha.set_key_value" / "Account" := set_account_key_succeeds

/-- One decoded registration with opening time 1, closing time 2 and commitment 1.
The codec projects its session digest to 7. -/
private def registration : String :=
  "\"" ++ String.ofList (List.replicate 128 '0') ++ "00000000000000010000000000000002" ++
    String.ofList (List.replicate 255 '0') ++ "1\""

private def pollWorld (owner : Option Bool) (direct eligible : Bool) : World Retail.State :=
  {retailAcctWorld with fam := {retailAcctWorld.fam with polls :=
    ⟨true, true, owner, direct, eligible, fun v => if v == registration then some ⟨7, 1, 2, 1⟩ else none,
     (·.id), fun _ => true, fun _ => .absent⟩}}

/-- A first registration succeeds and replay of the same registration fails. -/
theorem poll_registration_once :
    let register := Retail.exec alice alice ApplicationPoll.enrollment registration
    let ordinary := pollWorld (some false) false false
    register.succeeds ordinary = true ∧ (register *> register).succeeds ordinary = false := by
  decide +kernel

/-- With the same valid registration, only a direct write under an eligible schedule
passes the ML-DSA policy. A failed owner lookup never falls back to the ordinary owner. -/
theorem poll_registration_owner :
    let register := Retail.exec alice alice ApplicationPoll.enrollment registration
    register.succeeds (pollWorld none true true) = false ∧
    register.succeeds (pollWorld (some true) false true) = false ∧
    register.succeeds (pollWorld (some true) true false) = false ∧
    register.succeeds (pollWorld (some true) true true) = true := by
  decide +kernel

end Iroha.Isi.Witness.Registry
