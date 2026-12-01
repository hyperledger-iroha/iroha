import Iroha.Isi.Account.AliasBindings

/-!
# Rekeying authoritative lease owners and binding continuity records

`prepare_all_account_alias_lease_rekeys` scans the account-alias namespace even for unbound
leases. Each canonical stored row is checked before inspecting its owner. Binding labels must
each have an active prepared lease. The subsequent continuity-record pass appends an explicit
controller-replacement edge, including the previous signatory when one was present.
-/

namespace Iroha.Isi.Account.Rekey.Leases
open Iroha.Isi.Account.Alias

inductive ControllerType where | account | multisig | resolverTemplate | externalLink
  deriving DecidableEq

structure Controller where
  kind : ControllerType
  address : Option Nat
  resolver : Option String
  metadata : Nat
  deriving DecidableEq

structure Lease where
  selector : Selector
  nameHash : Nat
  owner : AccountId
  generation : UInt64
  controllers : List Controller
  status : Status
  expiry : Nat
  grace : Nat
  redemption : Nat
  /-- All unchanged fields, including pricing, metadata, freeze and registration evidence. -/
  rest : Nat

def active (r : Lease) (now : Nat) : Bool :=
  match r.status with
  | .tombstone _ => false
  | .frozen deadline => now ≥ deadline && now < r.expiry && now < r.grace && now < r.redemption
  | _ => now < r.expiry && now < r.grace && now < r.redemption

structure Codec where
  /-- Parse the canonical alias-name grammar; the data space is still textual here. -/
  parse : String → Option (String × Option String × String)
  address : AccountId → Option Nat
  selectorHash : Selector → Nat

abbrev Job := Label × Key × Lease

/-- Each stored value includes the result of the canonical decoder and trailing-byte check. -/
structure Namespace where
  rows : List (Key × Option Lease)
  catalog : List (String × DataSpaceId)

def controllersAfter (old new : Nat) (cs : List Controller) : List Controller :=
  cs.map fun c => if c.address = some old then {c with address := some new} else c

def guardControllers (old new : Nat) (cs : List Controller) : Check Unit := do
  let mut n := 0
  for c in cs do
    check (c.address != some new) .alreadyExists
    if c.address == some old then
      check (c.kind == .account) .malformed
      n := n + 1
  check (n == 1)

def stageOwner (c : Codec) (old new : AccountId) (r : Lease) : Check Lease := do
  let oldAddress ← need (c.address old) .malformed
  let newAddress ← need (c.address new) .malformed
  guardControllers oldAddress newAddress r.controllers
  return { r with
    owner := new
    controllers := controllersAfter oldAddress newAddress r.controllers
    generation := if r.owner == new then r.generation else (min (2^64-1) (r.generation.toNat+1)).toUInt64 }

def scan (c : Codec) (s : Namespace) (old new : AccountId) : Check (List Job) := do
  let mut plans : List Job := []
  for (key, encoded) in s.rows do
    if key.1 == acct then
      let r ← need encoded .malformed
      check (r.selector.suffix == acct && r.nameHash == c.selectorHash r.selector &&
        (r.selector.suffix,c.selectorHash r.selector) == key) .malformed
      let (name,domain,space) ← need (c.parse r.selector.label) .malformed
      let id ← need (s.catalog.lookup space) .malformed
      let spelling ← need ((s.catalog.find? (·.2 == id)).map Prod.fst) .malformed
      let label : Label := ⟨name,domain,id⟩
      let target : Target := ⟨spelling,id,.account name domain⟩
      check (r.selector == target.selector) .malformed
      if r.owner == old then
        let next ← stageOwner c old new r
        check ((plans.lookup label).isNone) .malformed
        plans := (label,key,next) :: plans
  return plans

def labels (s : Bindings) (old : AccountId) : List Label :=
  (s.byOwner old ++ ((s.byHistory old).filter (fun k => (s.history k).any (·.active == old))) ++
    (s.primaryLabel old).toList).eraseDups

def checkBindings (now : Nat) (ks : List Label) (jobs : List Job) : Check Unit := do
  for k in ks do
    let (_, record) ← need (jobs.lookup k) .policy
    check (active record now)

def extend (s : Bindings) (old new : AccountId) (k : Label) : Check History := do
  let h ← need (s.history k) .policy
  check (h.label == k && h.active == old)
  check (h.previous.length == h.provenance.length)
  if h.active == new then return h
  return { h with
    active := new
    signatory := s.accountKey new
    previous := h.previous ++ [h.active]
    keys := h.keys ++ h.signatory.toList
    provenance := h.provenance ++ [true] }

def plan (c : Codec) (s : Namespace) (bindings : Bindings) (old new : AccountId) :
    Check (List Job × List History) := do
  let jobs ← scan c s old new
  let ks := labels bindings old
  checkBindings bindings.directory.now ks jobs
  let histories ← ks.mapM (extend bindings old new)
  return (jobs,histories)

/-- After replacing the primary account row, insert each new binding, then reindex its history.
Writing the encoded authoritative lease touches precisely the keys returned by the SNS scan. -/
def applyPlan (ledgerAfterAccountChange : Ledger) (s : Namespace) (b : Bindings) (new : AccountId)
    (jobs : List Job) (histories : List History) : Namespace × Bindings :=
  ({s with rows := s.rows.map fun (key,r) =>
    (key,((jobs.find? (fun j => j.2.1 == key)).map (fun j => j.2.2)).or r)},
   histories.foldl (fun acc h => replaceHistory (bindLabel ledgerAfterAccountChange acc h.label new) h) b)

theorem stageOwner_owner (c : Codec) (old new : AccountId) {r r' : Lease}
    (h : stageOwner c old new r = .ok r') : r'.owner = new ∧ r'.selector = r.selector ∧
    r'.generation.toNat = (if r.owner = new then r.generation.toNat else min (2^64-1) (r.generation.toNat+1)) := by
  unfold stageOwner at h
  cases h₁ : c.address old <;> simp [h₁, need, Bind.bind, Except.bind] at h
  rename_i oldAddr
  cases h₂ : c.address new <;> simp [h₂] at h
  rename_i newAddr
  cases hg : guardControllers oldAddr newAddr r.controllers <;> simp [hg, Pure.pure, Except.pure] at h
  cases h
  by_cases he : r.owner = new <;> simp [he]
  omega

theorem extend_history (s : Bindings) (old new : AccountId) (hne : old ≠ new)
    (k : Label) (h : History) (next : History) (current : s.history k = some h)
    (ok : extend s old new k = .ok next) :
    next.previous = h.previous ++ [old] ∧ next.provenance = h.provenance ++ [true] ∧
    next.active = new ∧ next.keys = h.keys ++ h.signatory.toList := by
  unfold extend at ok
  by_cases hlabel : h.label = k <;> by_cases hactive : h.active = old <;>
    by_cases halign : h.previous.length = h.provenance.length <;>
    simp [current, need, check, hlabel, hactive, halign, hne, Bind.bind, Except.bind,
      Pure.pure, Except.pure] at ok
  cases ok
  simp

end Iroha.Isi.Account.Rekey.Leases
