import Iroha.Core.Witness
import Iroha.Isi.Custody.Repo
import Iroha.Isi.Custody.SettlementFxRegistry

/-! Success witnesses of the custody instructions that only touch their own tables: a repo margin
call and the installation of an FX corridor policy. -/

namespace Iroha.Isi.Witness.CustodyRepoFx

/-! ### Repo margin call -/
section Margin
open Iroha.Isi.Custody.Repo

def initiator : AccountId := ⟨1⟩
def counterparty : AccountId := ⟨2⟩
def cashDef : AssetDefId := ⟨10⟩
def collDef : AssetDefId := ⟨11⟩

/-- Agreement 5: initiated at time 1000, last margined at 1000, margin every 60 s, maturing at 10^6. -/
def agreement : Agreement :=
  ⟨⟨5, initiator, counterparty, none, cashDef, 100, collDef, 30, 0, 250, 1000000, 500, 60, true⟩,
    ⟨counterparty, cashDef, .global⟩, ⟨counterparty, collDef, .global⟩, 1000, 1000, none⟩

def repoState : State :=
  store ⟨fun _ => none, fun _ _ => false, fun _ _ => false, fun _ _ => false⟩ agreement

def repoWorld : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩, ⟨fun _ => [], fun _ => [], fun _ => none⟩,
    repoState⟩

/-- The counterparty calls margin at 70 s after the last check. -/
theorem margin_succeeds : (Margin.exec counterparty 5 70000).succeeds repoWorld = true := by
  decide +kernel
witness "iroha.repo" / "MarginCall" := margin_succeeds
end Margin

/-! ### FX corridor policy -/
section Policy
open Iroha.Isi.Custody.Settlement.Fx

def owner : AccountId := ⟨9⟩

def policy : Policy :=
  ⟨⟨1, ⟨1⟩, ⟨20⟩, ⟨2⟩, ⟨21⟩⟩, owner, 1, true, [("fx", "dst")], 3, 60, 10, 10, 1000, 5, 100, 100⟩

def fxState : State where
  registry := none
  feeds := fun i => if i = 3 then some (3, 1) else none
  spaceCatalog := fun s => if s = ⟨1⟩ then some "src" else if s = ⟨2⟩ then some "dst" else none
  restricted := fun _ => true
  graphPool := 0
  committeePool := 0
  network := 1
  escrowAccount := fun _ _ _ => ⟨77⟩

def fxWorld : World State :=
  ⟨⟨fun _ => some ⟨none⟩, fun _ => none, fun _ => 0, fun a => a == owner⟩,
    ⟨fun a => if a = owner then [⟨"CanManageFxCorridors", []⟩] else [], fun _ => [], fun _ => none⟩, fxState⟩

theorem setPolicy_succeeds : (setPolicy policy owner).succeeds fxWorld = true := by decide +kernel
witness "iroha.settlement" / "SetFxCorridorPolicy" := setPolicy_succeeds
end Policy

end Iroha.Isi.Witness.CustodyRepoFx
