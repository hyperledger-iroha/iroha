import Iroha.Isi.Registry.PermissionFee
import Iroha.Isi.Account.AliasDirectory

/-! Reward beneficiary recovery through the journal for the superseded revision. All protected
keys share the same current raw overlay and block preimages. The block-wide evidence check
consumes the resulting overlay in a subsequent stage. Certificate validation uses the Finance
registry's projected, restored Parliament attempts. -/
namespace Iroha.Isi.Account.Rekey.Rewards
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_within readResult_ok)
abbrev FeeView := Iroha.Isi.Registry.Permissions.Fee.WorldView
abbrev Custody := Iroha.Isi.Finance.Oracle.Fee.Custody
abbrev Bytes := List UInt8

structure Revision where
  original : AccountId
  index : UInt64
  account : AccountId
  previous : Option AccountId
  height : UInt64
  deriving DecidableEq

structure Codec where
  /-- Hash of canonical account display, and the canonical contract and custody hash path prefix. -/
  accountHash : AccountId → String
  scope : Custody → Option String
  path : String → Option String
  keyHash : String → String
  valueHash : Bytes → Bytes
  aliasBytes : AccountId × AccountId → Option Bytes
  decodeAlias : Bytes → Option (AccountId × AccountId)
  revisionBytes : Revision → Option Bytes
  decodeRevision : Bytes → Option Revision
  indexBytes : UInt64 → Option Bytes
  decodeIndex : Bytes → Option UInt64
  journalBytes : String → Bytes → Option Bytes

structure State where
  fee : FeeView
  height : UInt64
  raw : String → Option Bytes
  before : String → Option Bytes
  changed : List String

def pad (n : UInt64) : String :=
  let s := toString n.toNat
  String.ofList (List.replicate (20-s.length) '0') ++ s

def key (c : Codec) (scope leaf : String) := need (c.path (scope ++ "/" ++ leaf)) .malformed

def aliasKey (c : Codec) (scope : String) (a : AccountId) :=
  key c scope ("BeneficiaryAlias/" ++ c.accountHash a)

def revKey (c : Codec) (scope : String) (a : AccountId) (n : UInt64) :=
  key c scope ("BeneficiaryHistory/" ++ c.accountHash a ++ "/" ++ pad n)

def current (c : Codec) (scope : String) (a : AccountId) :=
  key c scope ("BeneficiaryCurrent/" ++ c.accountHash a)

def readVal (s : State) (k : String) (dec : Bytes → Option α) : Check (Option α) := do
  let some bytes := s.raw k | return none
  return some (← need (dec bytes) .malformed)

def store (s : State) (k : String) (v : Bytes) : State :=
  {s with raw := put s.raw k (some v), changed := (k :: s.changed).eraseDups}

def immutable (s : State) (k : String) (encode : Option Bytes) : Check State := do
  check (s.raw k).isNone .alreadyExists
  return store s k (← need encode .malformed)

def root (c : Codec) (s : State) (scope : String) (a : AccountId) : Check AccountId := do
  let some (a',original) ← readVal s (← aliasKey c scope a) c.decodeAlias | return a
  check (a' == a)
  return original

def owner (c : Codec) (s : State) (scope : String) (a : AccountId) : Check (Option Revision) := do
  let some n ← readVal s (← current c scope a) c.decodeIndex | return none
  let r ← need (← readVal s (← revKey c scope a n) c.decodeRevision)
  check (r.original == a && r.index == n)
  let v ← need (← readVal s (← aliasKey c scope r.account) c.decodeAlias)
  check (v == (r.account,a))
  if r.account != a then
    let v ← need (← readVal s (← aliasKey c scope a) c.decodeAlias)
    check (v == (a,a))
  return some r

def bounded (s : State) (a : AccountId) : Check Unit := do
  let n ← need (s.fee.codec.identityLength a) .malformed
  check (n ≤ 256)

def ensure (c : Codec) (s : State) (scope : String) (a : AccountId) : Check (AccountId × State) := do
  bounded s a
  let original ← root c s scope a
  bounded s original
  if (← owner c s scope original).isSome then return (original,s)
  check (original == a)
  let t ← immutable s (← aliasKey c scope a) (c.aliasBytes (a,original))
  let r : Revision := ⟨original,0,original,none,s.height⟩
  let t ← immutable t (← revKey c scope original 0) (c.revisionBytes r)
  let k ← current c scope original
  return (original,store t k (← need (c.indexBytes 0) .malformed))

def journal (c : Codec) (s : State) (scope oldKey : String) (oldValue : Bytes) : Check State := do
  let k ← key c scope ("HistoryJournal/" ++ pad s.height ++ "/" ++ c.keyHash oldKey)
  let bytes ← need (c.journalBytes oldKey (c.valueHash oldValue)) .malformed
  check ((s.raw k).all (· == bytes))
  return store s k bytes

def revise (c : Codec) (s : State) (scope : String) (old new : AccountId) : Check State := do
  bounded s new
  check (← readVal s (← aliasKey c scope new) c.decodeAlias).isNone .alreadyExists
  let (original,t) ← ensure c s scope old
  let prev ← need (← owner c t scope original)
  check (prev.account == old)
  check (prev.index.toNat + 1 < 2^64) .arithmetic
  let n := prev.index+1
  let t ← immutable t (← aliasKey c scope new) (c.aliasBytes (new,original))
  let next : Revision := ⟨original,n,new,some old,s.height⟩
  let t ← immutable t (← revKey c scope original n) (c.revisionBytes next)
  let k ← current c scope original
  let t := store t k (← need (c.indexBytes n) .malformed)
  let oldKey ← revKey c scope original prev.index
  let oldValue ← need (t.raw oldKey)
  journal c t scope oldKey oldValue

def plan (c : Codec) (w : World State) (old new : AccountId) : Check State := do
  if old == new then return w.fam
  let r ← Iroha.Isi.Registry.Permissions.Fee.validated w.fam.fee w.ledger
  let some binding := r.bind (·.payouts.getLast?) | return w.fam
  let scope ← need (c.scope binding.binding.custody) .malformed
  revise c w.fam scope old new

def exec (c : Codec) (old new : AccountId) : Prog State Unit := do
  let w ← view
  setFam (← readResult (plan c w old new))

theorem exec_ok (c old new) (w z : World State) :
    (exec c old new).run w = .ok ((),z) ↔ ∃ s, plan c w old new = .ok s ∧ z = {w with fam := s} := by
  isi_ok [exec,readResult_ok]

theorem exec_within (c old new) : (exec c old new).Within Effects.tables := by
  unfold exec
  effects [readResult_within]

theorem immutable_fresh {s : State} {k bytes t} (h : immutable s k bytes = .ok t) :
    s.raw k = none ∧ ∃ b, bytes = some b ∧ t.raw k = some b := by
  cases prior : s.raw k <;> cases bytes <;>
    simp [immutable,prior,check,need,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
  subst t
  simp [store,put]

end Iroha.Isi.Account.Rekey.Rewards
