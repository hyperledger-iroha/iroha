import Iroha.Isi.Witness.SettlementSort
import Iroha.Isi.Witness.CustodyRepoFx

/-! Success witnesses of repo initiation and reversal.

Account 1 (the initiator) borrows 1 unit (`10^28` counts) of asset 0 from account 2 against 4
counts of asset 1, at 2.50 percent for a repo of id 5 maturing at 10^6 ms. The initiator holds
consents (two `CanExecuteSettlement` permissions) for both of the counterparty's sources. Reversal
repays the principal plus interest before maturity (early repayment is allowed). -/

namespace Iroha.Isi.Witness.RepoPair
open Iroha.Isi.Custody Iroha.Isi.Custody.Settlement Iroha.Isi.Custody.Repo

def A : AccountId := ⟨1⟩
def B : AccountId := ⟨2⟩
def x : AssetDefId := ⟨0⟩
def y : AssetDefId := ⟨1⟩
def U : Nat := 10 ^ 28

def ledger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨B, x, .global⟩ then some (5 * U) else if k = ⟨A, y, .global⟩ then some 7 else none
  supply d := if d = x then 5 * U else if d = y then 7 else 0
  account a := a == A || a == B

def authz : Authz :=
  ⟨fun a => if a = A then [⟨"CanExecuteSettlement", [1]⟩, ⟨"CanExecuteSettlement", [2]⟩] else [], fun _ => [], fun _ => none⟩

def terms : Terms := ⟨5, A, B, none, x, U, y, 4, 0, 250, 1000000, 500, 60, true⟩

def encoding : Encoding where
  decode := fun s => if s = [1] then some ⟨⟨A, 5⟩, 11, ⟨B, x, .global⟩⟩ else if s = [2] then some ⟨⟨A, 5⟩, 22, ⟨B, y, .global⟩⟩ else none
  initiationHash := fun _ => 11
  maturityHash := fun _ => 22
  encodeOpening := fun _ _ _ => some [1]
  encodeClosing := fun _ _ => some [1]

def env : AssetExec := ⟨1, none, fun _ _ _ => 0, fun _ _ _ _ _ => some 1⟩

def emptyRepo : State := ⟨fun _ => none, fun _ _ => false, fun _ _ => false, fun _ _ => false⟩

def world (s : State) : World Full := ⟨ledger, authz, ⟨s, numericAt 9⟩⟩

theorem initiate_succeeds : (Opening.exec encoding env A terms 1000).succeeds (world emptyRepo) = true := by
  have h : Opening.exec encoding env A terms 1000 = Sort.opening' encoding env A terms 1000 := by
    rw [Sort.opening'_eq]
  rw [h]; decide +kernel
witness "iroha.repo" / "Initiate" := initiate_succeeds

/-- The agreement the initiation created. -/
def agreement : Agreement :=
  ⟨terms, ⟨B, x, .global⟩, ⟨B, y, .global⟩, 1000, 1000, none⟩

/-- After the initiation the initiator holds the borrowed unit (plus enough to cover interest), and
the counterparty holds the 4 counts of collateral. -/
def closeLedger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨A, x, .global⟩ then some (2 * U) else if k = ⟨B, y, .global⟩ then some 4 else none
  supply d := if d = x then 2 * U else if d = y then 4 else 0
  account a := a == A || a == B

def closeWorld : World Full := ⟨closeLedger, authz, ⟨store emptyRepo agreement, numericAt 9⟩⟩

theorem reverse_succeeds : (Closing.exec encoding env A 5 2000).succeeds closeWorld = true := by
  have h : Closing.exec encoding env A 5 2000 = Sort.closing' encoding env A 5 2000 := by
    rw [Sort.closing'_eq]
  rw [h]; decide +kernel
witness "iroha.repo" / "Reverse" := reverse_succeeds

end Iroha.Isi.Witness.RepoPair
