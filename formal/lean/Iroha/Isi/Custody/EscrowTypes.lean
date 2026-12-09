import Iroha.Core.Catalog

/-! Native escrow records, their three query indexes and optional cardinality anchor.
The optional outer row in `scopes` distinguishes absence from invalid canonical bytes.
Identifiers model the unsigned, big-endian value of the wire digest. -/

namespace Iroha.Isi.Custody.Escrow

abbrev Id := Nat

def orderbookId (id : Id) : Bool :=
  id / 2^224 == 0x53464f31 || id / 2^224 == 0x53464331

def controlledId (id : Id) : Bool := id / 2^224 == 0x49434c31

inductive Status where
  | openOffer | accepted | paymentSent | disputed | released | cancelled | resolved
  | locked | drawnDown | expired
  deriving DecidableEq, Inhabited, Repr

def Status.live : Status → Bool
  | .openOffer | .accepted | .paymentSent | .disputed | .locked => true
  | _ => false

inductive Kind where
  | marketplace | lock | conditional
  deriving DecidableEq, Inhabited, Repr

inductive Value where
  | boolean (b : Bool) | text (s : String) | quantity (q : Nat)
  deriving DecidableEq, Inhabited, Repr

inductive Predicate where
  | equals (v : Value) | quantityAtMost (q : Nat)
  deriving DecidableEq, Inhabited, Repr

inductive Condition where
  | oracle (id : String) (attestor : AccountId) (predicate : Predicate) (sequence : Nat)
  | within (id : String) (duration : Nat)
  deriving DecidableEq, Inhabited, Repr

def Condition.id : Condition → String
  | .oracle id .. | .within id _ => id

structure Attestation where
  who : AccountId
  value : Value
  evidence : Option Nat
  committed : Nat
  deriving Inhabited, Repr

structure ConditionState where
  condition : Condition
  attestation : Option Attestation := none
  satisfied : Option Nat := none
  deriving Inhabited, Repr

structure Resolution where
  resolver : AccountId
  buyerAmount : Nat
  sellerAmount : Nat
  evidence : List Nat
  time : Nat
  deriving Inhabited, Repr

structure Row where
  id : Id
  seller : AccountId
  buyer : Option AccountId := none
  definition : AssetDefId
  amount : Nat
  custody : AccountId
  status : Status
  kind : Kind
  remaining : Nat
  releaseAuthority : Option AccountId := none
  expires : Option Nat := none
  evidence : List Nat := []
  conditions : List ConditionState := []
  created : Nat
  accepted : Option Nat := none
  paid : Option Nat := none
  disputed : Option Nat := none
  closed : Option Nat := none
  resolution : Option Resolution := none
  deriving Inhabited, Repr

structure ScopeRow where
  asset : AssetDefId
  incarnation : Nat
  count : Nat
  revision : Nat
  deriving Inhabited, Repr

structure Tables where
  rows : Id → Option Row
  sellerIndex : AccountId → List Id
  buyerIndex : AccountId → Id → Bool
  statusIndex : Status → Id → Bool
  incarnation : AssetDefId → Option Nat
  scopeKey : AssetDefId → Nat → Option Nat
  scopes : Nat → Option (Option ScopeRow)
  encodableScope : ScopeRow → Bool
  /-- Finite key view of the canonical table, in unspecified order for membership scans. -/
  rowKeys : List Id := []

def put {α β : Type} [DecidableEq α] (table : α → β) (k : α) (v : β) :=
  fun j => if j = k then v else table j

def readScope (t : Tables) (d : AssetDefId) : Option (Option (Nat × ScopeRow)) := do
  let some inc := t.incarnation d | return none
  let k ← t.scopeKey d inc
  let some bytes := t.scopes k | return none
  let scope ← bytes
  guard (scope.asset == d && scope.incarnation == inc && scope.revision != 0)
  return some (k,scope)

def nextScopes (t : Tables) (r : Row) : Option (Nat → Option (Option ScopeRow)) := do
  if let some old := t.rows r.id then
    if old.definition != r.definition then
      guard (← readScope t old.definition).isNone
      guard (← readScope t r.definition).isNone
    return t.scopes
  let some (k,s) ← readScope t r.definition | return t.scopes
  guard (s.count + 1 < 2^64)
  guard (s.revision + 1 < 2^64)
  let s' := {s with count := s.count + 1, revision := s.revision + 1}
  guard (t.encodableScope s')
  return put t.scopes k (some (some s'))

private def reindex {α : Type} [DecidableEq α] (table : α → Id → Bool)
    (old : Option (α × Id)) (new : Option α) (id : Id) (key : α) (j : Id) : Bool :=
  if new == some key && j == id then true
  else if old == some (key,j) then false else table key j

private def sellers (t : Tables) (old : Option Row) (r : Row) (who : AccountId) : List Id :=
  let prior := match old with
    | some o => if o.seller = who then (t.sellerIndex who).erase o.id else t.sellerIndex who
    | none => t.sellerIndex who
  if r.seller = who then ((r.id :: prior.erase r.id).mergeSort) else prior

/-- Rust removes index entries using the previous *record's* ID and inserts with the new ID. -/
def publish (t : Tables) (r : Row) (scopes : Nat → Option (Option ScopeRow)) : Tables :=
  let old := t.rows r.id
  {t with rows := put t.rows r.id (some r), scopes := scopes
          rowKeys := if t.rowKeys.contains r.id then t.rowKeys else r.id :: t.rowKeys
          sellerIndex := sellers t old r
          buyerIndex := reindex t.buyerIndex
            (old.bind (fun o => o.buyer.map (fun b => (b,o.id)))) r.buyer r.id
          statusIndex := reindex t.statusIndex (old.map (fun o => (o.status,o.id))) (some r.status) r.id }

def store (t : Tables) (r : Row) : Option Tables := (nextScopes t r).map (publish t r)

theorem store_rows {t t' : Tables} {r : Row} (h : store t r = some t') :
    t'.rows = put t.rows r.id (some r) := by
  unfold store at h
  obtain ⟨_, _, rfl⟩ := Option.map_eq_some_iff.mp h
  rfl

end Iroha.Isi.Custody.Escrow
