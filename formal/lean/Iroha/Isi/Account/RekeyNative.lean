import Iroha.Isi.Account.RekeyAdmission
import Iroha.Isi.Account.AliasDirectory

/-!
# Canonical native multisig source of a controller transition

The registered native state and the optional account metadata copies are checked independently.
`Spec.signatories` is the iteration of the decoded BTreeMap. Numeric weight conversions and
quorum checks are explicit. A codec supplies parsing and ordering of complete cryptographic
key encodings, and the canonical controller-derived account identifier.
-/

namespace Iroha.Isi.Account.Rekey.Native
open Iroha.Isi.Account.Alias (Check check need readResult readResult_ok readResult_within)

structure Spec where
  signatories : List (AccountId × UInt8)
  quorum : UInt16
  ttl : UInt64
  deriving DecidableEq, Inhabited

structure Record where
  account : AccountId
  home : Option Nat
  spec : Spec
  deriving DecidableEq, Inhabited

structure Codec extends Admission.Codec where
  single : AccountId → Option Nat
  /-- Position in the canonical ordering by algorithm name and complete key bytes. -/
  keyOrdering : Nat → Option Nat

structure State where
  /-- Outer none means the storage key is absent; inner none is a decoding failure. -/
  native : AccountId → Option (Option Record)
  specMeta : AccountId → Option (Option Spec)
  homeMeta : AccountId → Option (Option (Option Nat))

def weight (spec : Spec) : Nat := (spec.signatories.map (fun m => m.2.toNat)).sum

/-- Rust constructs MultisigMember values in map order, then sorts canonical complete keys
before testing for repeated members and constructing the identity. -/
def derive (c : Codec) (spec : Spec) : Check AccountId := do
  let members ← spec.signatories.mapM fun (account,w) => do
    let key ← need (c.single account) .policy
    check (w != 0)
    let rank ← need (c.keyOrdering key) .malformed
    return (rank,key,w.toUInt16)
  let sorted := members.mergeSort (fun a b => a.1 ≤ b.1)
  check (!sorted.isEmpty && sorted.length ≤ 65535 && spec.quorum != 0)
  check ((sorted.map Prod.fst).eraseDups.length == sorted.length)
  check (spec.quorum.toNat ≤ weight spec)
  return c.account (.multisig spec.quorum (sorted.map Prod.snd))

/-- A metadata copy is optional, but malformed or contradictory copies reject. -/
def matchCopy [DecidableEq α] (copy : Option (Option α)) (expected : α) : Check Unit := do
  if let some encoded := copy then
    let value ← need encoded .malformed
    check (value == expected) .policy

def read (c : Codec) (w : World State) (id : AccountId) : Check (Option Record) := do
  check (w.ledger.account id) .notFound
  let some bytes := w.fam.native id | return none
  let r ← need bytes .malformed
  check (r.account == id)
  -- The native Quorum implementation sums into u32.
  check (r.spec.quorum.toNat ≤ (weight r.spec % 2^32))
  check (r.spec.signatories.all fun kv => (c.single kv.1).isSome)
  let expected ← derive c r.spec
  check (expected == id)
  check (w.ledger.account id) .notFound
  matchCopy (w.fam.specMeta id) r.spec
  matchCopy (w.fam.homeMeta id) r.home
  return some r

/-- A multisig controller must have its canonical native registration row. -/
def previous (c : Codec) (id : AccountId) : Prog State (Option Record) := do
  let w ← view
  let r ← readResult (read c w id)
  require ((c.single id).isSome || r.isSome) .policy
  return r

theorem previous_ok (c : Codec) (id : AccountId) (w w' : World State) (r : Option Record) :
    (previous c id).run w = .ok (r,w') ↔
    read c w id = .ok r ∧ ((c.single id).isSome = true ∨ r.isSome = true) ∧ w' = w := by
  isi_ok [previous, readResult_ok]
  grind

theorem missing_native_multisig (c : Codec) (id : AccountId) (w : World State)
    (single : c.single id = none) (existsAccount : w.ledger.account id = true)
    (missing : w.fam.native id = none) :
    (previous c id).run w = .error .policy := by
  have hr : read c w id = .ok none := by
    simp [read, existsAccount, missing, check, Bind.bind, Except.bind, Pure.pure, Except.pure]
  simp [previous, hr, readResult, single]

theorem checked_weight {c : Codec} {id : AccountId} {w w' : World State} {r : Record}
    (h : (previous c id).run w = .ok (some r,w')) :
    r.account = id ∧ r.spec.quorum.toNat ≤ weight r.spec % 2^32 := by
  have ok := ((previous_ok ..).1 h).1
  unfold read at ok
  cases ha : w.ledger.account id <;> simp [ha, check, Bind.bind, Except.bind] at ok
  cases hb : w.fam.native id <;> simp [hb, Pure.pure, Except.pure] at ok
  rename_i bytes
  cases bytes <;> simp [need] at ok
  rename_i row
  by_cases target : row.account = id <;> simp [target] at ok
  by_cases hw : row.spec.quorum.toNat ≤ weight row.spec % 2 ^ 32 <;> simp [hw] at ok
  repeat split at ok <;> simp_all

theorem previous_within (c : Codec) (id : AccountId) :
    (previous c id).Within Effects.none := by unfold previous; effects [readResult_within]

end Iroha.Isi.Account.Rekey.Native
