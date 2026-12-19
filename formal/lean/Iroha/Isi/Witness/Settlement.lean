import Iroha.Isi.Witness.EscrowNative
import Iroha.Isi.Custody.SettlementCatalogue
import Iroha.Isi.Custody.SettlementAtomicCatalogue

/-! Fixture and atomic-settlement witness. `SettlementPair` adds delivery- and payment-versus-payment.

Accounts 1 and 2 exist; account 1 owns 5 units of asset 0 and account 2 owns 7 units of asset 1, all
in the global scope. The standard numeric fixture is used at block time 9. Account 1 holds the
settlement consents of its own intents. Atomic settlement sends 3 units of asset 0 from account 1 to
account 2. -/

namespace Iroha.Isi.Witness.Settlement
open Iroha.Isi.Custody Iroha.Isi.Custody.Settlement

def A : AccountId := ⟨1⟩
def B : AccountId := ⟨2⟩
def x : AssetDefId := ⟨0⟩
def y : AssetDefId := ⟨1⟩

def ledger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨A, x, .global⟩ then some 5 else if k = ⟨B, y, .global⟩ then some 7 else none
  supply d := if d = x then 5 else if d = y then 7 else 0
  account a := a == A || a == B

/-- Account 1 holds the consent of account 2's delivery for the intent `(A, 1)`. -/
def authz : Authz :=
  ⟨fun a => if a = A then [⟨"CanExecuteSettlement", [1]⟩] else [], fun _ => [], fun _ => none⟩

def ctx : Bilateral.Context where
  encoding := ⟨fun _ => some ⟨⟨A, 1⟩, 99, ⟨B, y, .global⟩⟩, fun _ _ => 99⟩
  transcript := ⟨1, none, fun _ _ _ => 0, fun _ _ _ _ _ => some 1⟩
  encodeBinding := fun _ _ _ _ => some [1]
  height := 1
  createdMs := 1

/-- Account 1 delivers 3 units of asset 0 against 4 units of asset 1 from account 2. -/
def proposal : Proposal :=
  ⟨⟨A, 1⟩, ⟨A, B, x, 3, 0⟩, ⟨B, A, y, 4, 0⟩, .deliveryThenPayment, .allOrNothing, 0⟩

def bilateral : World Bilateral.Full := ⟨ledger, authz, ⟨fun _ => none, Witness.numericAt 9⟩⟩

/-! ### Atomic settlement: account 1 sends 3 units of asset 0 to account 2 -/

def atomicCtx : Atomic.Context where
  direct := some 7
  link := fun _ => some none
  original := fun _ => none
  encoding := ⟨fun _ => none, fun _ => some 99⟩
  controls := fun _ => some [1]
  receipt := fun _ => 0
  height := 1
  blockHash := 0
  createdMs := 1

def intent : Atomic.Intent := ⟨1, ⟨A, 1⟩, [⟨⟨A, x, .global⟩, B, 3⟩], [], ⟨10, by decide⟩, 0⟩

def atomicWorld : World Atomic.Full :=
  ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨1, fun _ => none, Witness.Escrow.native Witness.Escrow.unit, fun _ => none⟩⟩

theorem atomic_succeeds : (Atomic.exec atomicCtx A intent).succeeds atomicWorld = true := by
  decide +kernel
witness "iroha.settlement" / "Atomic" := atomic_succeeds

end Iroha.Isi.Witness.Settlement
