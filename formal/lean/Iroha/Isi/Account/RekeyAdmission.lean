import Iroha.Core.Catalog

/-!
# Admission and the first controller replacement checks

The initial executor authorizes a direct `ReplaceAccountController`. The same internal
replacement routine is also called after recovery quorum. Its proposal, algorithm and identity
checks are shared by both entry points. The boolean genesis argument belongs to the enclosing
initial-executor validation. Canonical public key parsing, identifier derivation and the
serialization of account hash prefixes are supplied by the codec.
-/

namespace Iroha.Isi.Account.Rekey.Admission

structure Policy where
  /-- Complete policy identity, including fields beyond the allowed algorithm list. -/
  identity : Nat
  algorithms : List Nat
  deriving DecidableEq

structure Original where
  header : Nat
  policy : Policy
  parameter : Nat

structure State where
  liveStateKeys : List String
  /-- Original genesis source, only when executing at its original installation scope. -/
  original : Option Original
  header : Nat
  beforeBlock : Option Policy
  current : Option Policy
  parameter : Option Nat

inductive Controller where
  | single (key : Nat)
  | multisig (threshold : UInt16) (members : List (Nat × UInt16))
  deriving DecidableEq

structure Codec where
  account : Controller → AccountId
  livePrefix : AccountId → String
  algorithm : Nat → Option Nat

def token (src : AccountId) : Perm := ⟨"CanReplaceAccountController", [src.id]⟩

/-- Direct permission lookup first requires the submitting account to exist. Direct and role
permissions then use the exact registered token including its target account. -/
def authorize {σ} (genesis : Bool) (authority src : AccountId) : Prog σ Unit := do
  if genesis || authority == src then pure () else
    let w ← view
    require (w.ledger.account authority) .notFound
    requirePerm authority (token src)

theorem authorize_ok {σ} {u : Unit} (g : Bool) (a src : AccountId) (w w' : World σ) :
    (authorize g a src).run w = .ok (u, w') ↔
      (g = true ∨ a = src ∨ (w.ledger.account a = true ∧ w.authz.holds a (token src) = true)) ∧
      w' = w := by
  cases u
  cases g <;> by_cases he : a = src <;> by_cases ha : w.ledger.account a = true <;>
    by_cases hp : w.authz.holds a (token src) = true <;> simp [authorize, he, ha, hp] <;> exact eq_comm

/-- Ordinary admission reads the policy committed before the block. Genesis checks the
current policy and parameter against the original source for this header. -/
def cutPolicy (s : State) : Option Policy :=
  match s.original with
  | none => s.beforeBlock
  | some o =>
    if s.header = o.header ∧ s.current = some o.policy ∧ s.parameter = some o.parameter
    then s.current else none

theorem ordinary_cut (s : State) (h : s.original = none) :
    cutPolicy s = s.beforeBlock := by
  simp [cutPolicy, h]

theorem genesis_requires_current (s : State) (o : Original) (h : s.original = some o)
    (missing : s.current = none) : cutPolicy s = none := by
  simp [cutPolicy, h, missing]

def Controller.keys : Controller → List Nat
  | .single k => [k]
  | .multisig _ ms => ms.map Prod.fst

/-- Check every member's key in order, short-circuiting on malformed or disallowed keys.
Rust maps both failures to an invariant violation. -/
def allAdmitted (c : Codec) (policy : Policy) (request : Controller) : Bool :=
  request.keys.all fun key => (c.algorithm key).any policy.algorithms.contains

def noLive (c : Codec) (s : State) (src : AccountId) : Bool :=
  !s.liveStateKeys.any (fun k => k.startsWith (c.livePrefix src))

/-- Common prefix of `replace_account_controller` up to the read of previous multisig state.
The direct handler reads the old account to capture its controller for an event before this
prefix. Recovery calls this prefix after it invalidates all outstanding proposals. -/
def commonPrefix (c : Codec) (src : AccountId) (request : Controller) : Prog State Unit := do
  let w ← view
  require (noLive c w.fam src) .unauthorized
  let policy ← expect (cutPolicy w.fam) .policy
  require (allAdmitted c policy request) .policy
  require (c.account request != src) .malformed
  require (!(w.ledger.account (c.account request))) .alreadyExists

def admissible (c : Codec) (w : World State) (src : AccountId) (request : Controller) : Prop :=
  noLive c w.fam src = true ∧ ∃ policy, cutPolicy w.fam = some policy ∧
    allAdmitted c policy request = true ∧ c.account request ≠ src ∧
    w.ledger.account (c.account request) = false

theorem prefix_ok (c : Codec) (src : AccountId) (request : Controller) (w w' : World State) :
    (commonPrefix c src request).run w = .ok ((), w') ↔ admissible c w src request ∧ w' = w := by
  unfold admissible
  isi_ok [commonPrefix, bne_iff_ne, and_assoc]
  grind

theorem allowed_algorithms (c : Codec) (src : AccountId) (request : Controller) (w w' : World State)
    (h : (commonPrefix c src request).run w = .ok ((), w')) :
    ∃ policy, cutPolicy w.fam = some policy ∧
      ∀ k ∈ request.keys, ∃ algorithm, c.algorithm k = some algorithm ∧ algorithm ∈ policy.algorithms := by
  obtain ⟨⟨_, p, hp, hadmit, _, _⟩, _⟩ := (prefix_ok ..).1 h
  refine ⟨p, hp, fun k hk => ?_⟩
  have h := List.all_eq_true.1 hadmit k hk
  cases ha : c.algorithm k with
  | none => simp [ha] at h
  | some algorithm => exact ⟨algorithm, rfl, by simpa [ha] using h⟩

theorem pending_precludes_replace (c : Codec) (src : AccountId) (req : Controller)
    (w : World State) (key : String) (hk : key ∈ w.fam.liveStateKeys)
    (hp : key.startsWith (c.livePrefix src) = true) :
    (commonPrefix c src req).run w = .error .unauthorized := by
  have h : w.fam.liveStateKeys.any (fun k => k.startsWith (c.livePrefix src)) = true :=
    List.any_eq_true.2 ⟨key, hk, hp⟩
  simp [commonPrefix, noLive, h]

/-- The direct entry point reads the source account for its ControllerReplaced event. -/
def directPrefix (c : Codec) (genesis : Bool) (authority src : AccountId) (request : Controller) :
    Prog State Unit := do
  authorize genesis authority src
  let w ← view
  require (w.ledger.account src) .notFound
  commonPrefix c src request

theorem direct_ok (c : Codec) (g : Bool) (a src : AccountId) (r : Controller) (w w' : World State) :
    (directPrefix c g a src r).run w = .ok ((), w') ↔
    (g = true ∨ a = src ∨ (w.ledger.account a = true ∧ w.authz.holds a (token src) = true)) ∧
    w.ledger.account src = true ∧ admissible c w src r ∧ w' = w := by
  isi_ok [directPrefix, authorize_ok, prefix_ok]

theorem commonPrefix_within (c : Codec) (s : AccountId) (r : Controller) :
    (commonPrefix c s r).Within Effects.none := by
  unfold commonPrefix
  effects

end Iroha.Isi.Account.Rekey.Admission
