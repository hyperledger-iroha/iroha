import Iroha.Isi.Account.RekeyNative
import Iroha.Isi.Account.RekeyLeases

/-! Principal, metadata and transaction-sequence rows in rekey_account_id.
The account value is copied before the alias and UAID directories are rebuilt. A transaction
sequence is overwritten at the destination only when a sequence existed at the predecessor.
The encrypted or otherwise uninterpreted fields of the account are preserved verbatim. -/
namespace Iroha.Isi.Account.Rekey.AccountRows

open Iroha.Isi.Account.Alias (Bindings put)

structure Data where
  /-- Metadata excluding the two typed reserved multisig entries in Native.State. -/
  metadata : List (String × String)
  opaqueIds : List Nat
  deriving DecidableEq

structure State where
  data : AccountId → Option Data
  aliases : Bindings
  native : Native.State
  sequence : AccountId → Option UInt64

/-- Move a component of the whole account value, replacing a destination component even when
the incoming optional component is absent. -/
def copy [DecidableEq α] (t : α → Option β) (src dst : α) : α → Option β :=
  put (put t src none) dst (t src)

def copied (s : State) (old new : AccountId) : State :=
  let b := s.aliases
  let n := s.native
  {s with
    data := copy s.data old new
    aliases := {b with primaryLabel := copy b.primaryLabel old new, uaid := copy b.uaid old new}
    native := {n with specMeta := copy n.specMeta old new, homeMeta := copy n.homeMeta old new}}

def replace (old new : AccountId) : Prog State Unit := do
  ledger (.account old false)
  ledger (.account new true)
  modifyFam (fun s => copied s old new)

/-- Transaction sequences have their own map and conditional source removal. -/
def sequences (old new : AccountId) (s : State) : State :=
  if (s.sequence old).isSome then {s with sequence := copy s.sequence old new} else s

def accounts (l : Ledger) (old new : AccountId) : Ledger :=
  {l with account := put (put l.account old false) new true}

theorem replace_ok (old new : AccountId) (w w' : World State) :
    (replace old new).run w = .ok ((),w') ↔
    w' = {w with ledger := accounts w.ledger old new, fam := copied w.fam old new} := by
  change .ok ((), {w with ledger := accounts w.ledger old new, fam := copied w.fam old new}) =
    (Except.ok ((), w') : Except Err _) ↔ _
  simp [eq_comm]

theorem replace_within (old new : AccountId) :
    (replace old new).Within {fam := true, registers := true} := by unfold replace; effects

theorem principal_identity (old new : AccountId) (hne : old ≠ new) (w w' : World State)
    (run : (replace old new).run w = .ok ((),w')) :
    w'.ledger.account old = false ∧ w'.ledger.account new = true ∧
    w'.fam.data new = w.fam.data old ∧ w'.fam.data old = none ∧
    w'.fam.aliases.primaryLabel new = w.fam.aliases.primaryLabel old ∧
    w'.fam.aliases.uaid new = w.fam.aliases.uaid old ∧
    w'.fam.native.specMeta new = w.fam.native.specMeta old ∧
    w'.fam.native.homeMeta new = w.fam.native.homeMeta old := by
  rw [(replace_ok ..).1 run]
  simp [accounts,copied,copy,put,hne]

theorem sequence_result (s : State) (old new : AccountId) (hne : old ≠ new) :
    (sequences old new s).sequence old = none ∧
    (sequences old new s).sequence new = (s.sequence old).or (s.sequence new) := by
  cases h : s.sequence old <;> simp [sequences,h,copy,put,hne]

end Iroha.Isi.Account.Rekey.AccountRows
