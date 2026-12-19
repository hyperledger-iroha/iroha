import Iroha.Isi.Witness.EscrowNative
import Iroha.Isi.Custody.LockCatalog

/-! Shared fixture of the lock witnesses, on the composed numeric world: an empty contract table, no
order or channel markers, and a constant canonical encoder. Escrow 7 is a lock of one unit of asset 0
(seller 1, beneficiary 3, custody account 2). The standard ledger fixture gives the custody account
the unit; `sellerLedger` gives the unit to account 1 for openings. -/

namespace Iroha.Isi.Witness.Lock
open Iroha.Isi.Custody Iroha.Isi.Custody.Locks Iroha.Isi.Custody.Locks.Native
open Iroha.Isi.Witness.Escrow

def fillContract : ContractTables := by
  repeat' first | exact none | exact [] | exact default | intro _ | constructor

def lock : Escrow.Row :=
  {unit with kind := .lock, status := .locked, buyer := some buyer, expires := some 9}

def stateOf (r : Escrow.Row) (now : UInt64 := 9) : Locks.Native.State where
  native := ⟨Escrow.stateOf r, numericAt now, codec⟩
  contract := fillContract
  orderMarker := fun _ => none
  channelMarker := fun _ => none
  pinned := fun _ => false
  encode := fun _ _ _ _ _ _ _ _ _ => some [1]

def worldOf (r : Escrow.Row) (l : Ledger := custodyLedger) : World Locks.Native.State :=
  ⟨l, authz, stateOf r⟩

end Iroha.Isi.Witness.Lock
