import Iroha.Core.Witness
import Iroha.Isi.Asset.Controls

/-! Shared base worlds for the asset-family success witnesses: an empty ledger with a single
numeric definition and funded accounts, and a retail-maintenance state in which nothing is
enrolled (settlement is then a no-op). -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset

def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩
def def1 : AssetDefId := ⟨10⟩

/-- Integer-valued definition, no cap. -/
def intSpec : NumericSpec := ⟨none⟩

/-- Two existing accounts; definition 10 exists; alice holds 100 whole units. -/
def ledger0 : Ledger :=
  ⟨fun d => if d = def1 then some intSpec else none,
   fun k => if k = ⟨alice, def1, .global⟩ then some (100 * 10 ^ 28) else none,
   fun d => if d = def1 then 100 * 10 ^ 28 else 0,
   fun a => a = alice || a = bob⟩

def noIdx : Maintenance.Indices :=
  ⟨[], fun _ => false, fun _ => false, fun _ => false, fun _ => 0, fun _ => none, fun _ => false,
    fun _ => none, 0⟩

def noTree : Maintenance.Tree := ⟨.ok none, fun _ => .ok none⟩
def noEvidence : Maintenance.Evidence :=
  ⟨fun _ => .ok none, fun _ => .ok none, fun _ => none, fun _ => none, noTree⟩
def noHashes : Maintenance.Hashes :=
  ⟨0, fun _ _ => 0, fun _ => .ok 0, fun _ => .ok 0, fun _ _ _ => .ok 0, fun _ => .ok 0⟩

/-- Alice owns definition 10; no genesis; nothing stored. -/
def ctl0 : Controls.State :=
  ⟨fun d => if d = def1 then some alice else none, 5, false, fun _ => none,
    ⟨fun _ => none, fun _ => none, [], fun _ _ => .ok none, fun _ => none, fun _ => none⟩,
    fun _ => .ok none⟩

def maint0 : Maintenance.State :=
  ⟨ctl0, 5, 1, fun _ => .ok none, .ok none, fun _ _ => .ok none, noHashes, noEvidence, .ok none,
    fun _ => .ok none, noIdx, [], [], ⟨none, fun _ => false, fun _ => 0⟩⟩

def maintWorld : World Maintenance.State := ⟨ledger0, emptyAuthz, maint0⟩

end Iroha.Isi.Witness.Asset
