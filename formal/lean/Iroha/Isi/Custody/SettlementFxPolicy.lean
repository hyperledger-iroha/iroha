import Iroha.Isi.Custody.SettlementBilateral

/-! FX corridor entity and policy checks. The policy preflight returns the successor registry
before source-bound parameter-graph admission and installation. Reserve preflight ends before
the controller-policy and asset-owner stages. -/

namespace Iroha.Isi.Custody.Settlement.Fx

structure Corridor where
  policyId : Nat
  sourceSpace : DataSpaceId
  sourceAsset : AssetDefId
  destinationSpace : DataSpaceId
  destinationAsset : AssetDefId
  deriving DecidableEq

structure Policy extends Corridor where
  owner : AccountId
  revision : UInt64
  enabled : Bool
  /-- (domain label, data space alias in its qualified domain ID). -/
  allowedDomains : List (String × String)
  feedId : Nat
  maxOracleAge : UInt64
  maxSource : Nat
  maxDestination : Nat
  windowMs : UInt64
  maxCount : UInt64
  maxWindowSource : Nat
  maxWindowDestination : Nat
  deriving DecidableEq

structure Usage where
  windowStart : UInt64
  settlements : UInt64
  sourceAmount : Nat
  destinationAmount : Nat
  deriving DecidableEq, Inhabited

structure Registry where
  /-- The finite policy map, preserving the retained key independently of its embedded identity. -/
  policyRows : List (Nat × Policy)
  usage : Nat → Option Usage

def Registry.policies (r : Registry) (i : Nat) : Option Policy :=
  (r.policyRows.find? (fun entry => entry.1 == i)).map Prod.snd

structure State where
  /-- Absent custom parameter, malformed/mismatched parameter, or decoded registry. -/
  registry : Option (Option Registry)
  /-- Feed ID and config version read at the lookup key. -/
  feeds : Nat → Option (Nat × UInt64)
  spaceCatalog : DataSpaceId → Option String
  restricted : AssetDefId → Bool
  graphPool : Nat
  committeePool : Nat
  network : Nat
  escrowAccount : Nat → Corridor → AssetDefId → AccountId

def getRegistry (s : State) : Option Registry :=
  match s.registry with
  | none => some ⟨[],fun _ => none⟩
  | some r => r

def staticValid (p : Policy) : Bool :=
  p.revision != 0 &&
  p.sourceSpace != universal && p.destinationSpace != universal &&
  p.sourceSpace != p.destinationSpace && p.sourceAsset != p.destinationAsset &&
  !p.allowedDomains.isEmpty && p.maxOracleAge != 0 &&
  p.maxSource != 0 && p.maxDestination != 0 && p.maxWindowSource != 0 && p.maxWindowDestination != 0 &&
  p.maxSource ≤ p.maxWindowSource && p.maxDestination ≤ p.maxWindowDestination &&
  p.windowMs != 0 && p.maxCount != 0

def entityChecks (p : Policy) (w : World State) : Bool :=
  staticValid p && w.ledger.account p.owner &&
  (w.fam.feeds p.feedId).any (fun f => f.1 == p.feedId) &&
  (w.fam.spaceCatalog p.sourceSpace).isSome &&
  (w.fam.spaceCatalog p.destinationSpace).any
    (fun alias => p.allowedDomains.all (fun d => d.2 == alias)) &&
  (w.ledger.spec p.sourceAsset).isSome && w.fam.restricted p.sourceAsset &&
  (w.ledger.spec p.destinationAsset).isSome && w.fam.restricted p.destinationAsset

def policyAuthority (w : World State) (a : AccountId) (id : Nat) : Bool :=
  w.authz.holds a ⟨"CanManageFxCorridors", []⟩ || w.authz.holds a ⟨"CanSetFxCorridorPolicy", [id]⟩

def escrow (s : State) (p : Policy) : AccountId :=
  s.escrowAccount s.network p.toCorridor p.destinationAsset

def setRevision (w : World State) (p : Policy) (reg : Registry) : Bool :=
  match reg.policies p.policyId with
  | none => !w.ledger.account (escrow w.fam p) && p.revision == 1
  | some prev => prev.owner == p.owner && prev.toCorridor == p.toCorridor &&
    (prev.revision.toNat + 1 < 2^64) && (p.revision.toNat == prev.revision.toNat + 1)

def insertPolicy (reg : Registry) (p : Policy) : Registry :=
  {reg with policyRows := (p.policyId,p) :: reg.policyRows.filter (fun e => e.1 != p.policyId)}

def preparePolicy (p : Policy) (a : AccountId) : Prog State Registry := do
  let w ← view
  require (policyAuthority w a p.policyId) .unauthorized
  require (entityChecks p w) .policy
  let reg ← expect (getRegistry w.fam) .malformed
  require (setRevision w p reg) .policy
  pure (insertPolicy reg p)

theorem preparePolicy_ok (p : Policy) (a : AccountId) (w w' : World State) (r : Registry) :
    (preparePolicy p a).run w = .ok (r, w') ↔ policyAuthority w a p.policyId = true ∧
      entityChecks p w = true ∧ ∃ old, getRegistry w.fam = some old ∧
        setRevision w p old = true ∧ r = insertPolicy old p ∧ w' = w := by
  isi_ok [preparePolicy]

theorem exact_revision {p prev : Policy} {a : AccountId} {w w' : World State} {r old : Registry}
    (h : (preparePolicy p a).run w = .ok (r, w')) (hr : getRegistry w.fam = some old)
    (hp : old.policies p.policyId = some prev) :
    p.revision.toNat = prev.revision.toNat + 1 ∧ p.owner = prev.owner ∧ p.toCorridor = prev.toCorridor ∧
    r.policies p.policyId = some p ∧ r.usage = old.usage := by
  obtain ⟨_, _, r₀, h₀, next, rfl, _⟩ := (preparePolicy_ok ..).1 h
  rw [hr] at h₀
  cases h₀
  simp [setRevision, hp] at next
  simp [insertPolicy,Registry.policies]
  grind

structure ReserveInstruction where
  policyId : Nat
  revision : UInt64
  asset : AssetDefId
  amount : Nat

inductive ReserveAction where
  | fund | refund
  deriving DecidableEq

def reservePreflight (action : ReserveAction) (i : ReserveInstruction) (a : AccountId) :
    Prog State Policy := do
  let w ← view
  let r ← expect (getRegistry w.fam) .malformed
  let p ← expect (r.policies i.policyId) .notFound
  require (entityChecks p w) .policy
  require (a == p.owner) .unauthorized
  require (i.revision == p.revision && i.asset == p.destinationAsset) .policy
  require (!(action == .refund && p.enabled)) .policy
  require (i.amount != 0) .policy
  let spec ← expect (w.ledger.spec i.asset) .notFound
  require (spec.admits i.amount) .spec
  pure p

theorem reserve_exact {act : ReserveAction} {i : ReserveInstruction} {a : AccountId}
    {w w' : World State} {p : Policy} (h : (reservePreflight act i a).run w = .ok (p, w')) :
    a = p.owner ∧ i.revision = p.revision ∧ i.asset = p.destinationAsset ∧ i.amount ≠ 0 ∧
    (act = .refund → p.enabled = false) ∧ w' = w := by
  simp only [reservePreflight, bind_ok_iff, view_ok_iff, expect_ok_iff, require_ok_iff, pure_ok_iff,
    exists_eq_left, exists_and_left, and_assoc, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq,
    bne_iff_ne] at h
  grind

end Iroha.Isi.Custody.Settlement.Fx
