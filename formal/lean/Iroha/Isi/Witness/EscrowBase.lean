import Iroha.Core.Witness
import Iroha.Isi.Custody.EscrowProgress

/-! Shared fixture of the escrow witnesses. The table holds one marketplace escrow `7`: seller 1
offers 5 units of asset 0 held at custody account 2. The block time is 100. The native-capture
service profile is not installed (`serviceCatalog` answers "absent"), which is a legitimate runtime
configuration: capture writes are then skipped. The controller table is empty, so the generic
handlers apply. -/

namespace Iroha.Isi.Witness.Escrow
open Iroha.Isi.Custody Iroha.Isi.Custody.Escrow

def runtime : Capture.Runtime := {
  (by repeat' first | exact none | exact [] | exact default | intro _ | constructor : Capture.Runtime) with
  serviceCatalog := fun _ => some none }

def uidTables : UidTables := by repeat' first | exact none | exact [] | exact default | intro _ | constructor

def kernel : Kernel := ⟨fun _ _ _ => none, fun _ _ _ _ => false⟩

def ctx : Context :=
  ⟨100, kernel, fun _ _ => ⟨2⟩, fun _ => some 1, fun _ _ _ _ => true, fun _ _ _ _ _ _ => true, runtime,
    some ["Ed25519"]⟩

def seller : AccountId := ⟨1⟩
def buyer : AccountId := ⟨3⟩

def row : Row :=
  {id := 7, seller, definition := ⟨0⟩, amount := 5, custody := ⟨2⟩, status := .openOffer,
   kind := .marketplace, remaining := 5, created := 0}

/-- Tables holding the single row `r` under key 7. -/
def tablesOf (r : Row) : Tables where
  rows := fun i => if i = 7 then some r else none
  sellerIndex := fun a => if a = r.seller then [7] else []
  buyerIndex := fun a i => (r.buyer == some a) && i == 7
  statusIndex := fun s i => s == r.status && i == 7
  incarnation := fun _ => none
  scopeKey := fun _ _ => none
  scopes := fun _ => none
  encodableScope := fun _ => true
  rowKeys := [7]

def stateOf (r : Row) : State := ⟨tablesOf r, ctx, uidTables, fun _ => none, fun _ => none⟩

def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def worldOf (r : Row) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩, authz, stateOf r⟩

end Iroha.Isi.Witness.Escrow
