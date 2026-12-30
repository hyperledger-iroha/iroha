import Iroha.Isi.Account.RekeyBalances
import Iroha.Isi.Account.AliasDirectory

/-!
# Metadata and derived balance indexes in the rekey loop

`partitions` is a finite enumeration covering the source account's live balance range at the
loop. It may include extra entries; all membership tests read the shared ledger. Count arithmetic
is stated on states satisfying the Rust `expect` preconditions (the transaction's count is
defined and nonzero when removing a membership, and adding a new membership fits in u64).
The metadata move is outside the branch that found a balance. The quantity-observation bit is
updated for every snapshotted partition, including one removed in the intervening settlement.
-/

namespace Iroha.Isi.Account.Rekey.Indexes
open Iroha.Isi.Account.Alias (put)

structure State where
  metadata : AssetKey → Option (List (String × String))
  assetDefinitionDomains : AssetDefId → Option Nat
  byDomain : Nat → AssetKey → Bool
  definitionAssets : AssetDefId → AssetKey → Bool
  counts : AssetDefId → Option Nat
  holders : AssetDefId → AccountId → Bool
  nonzero : AssetDefId → AccountId → Bool
  observationOwned : Bool
  observedUnowned : Bool

def decrement (n : Option Nat) : Option Nat :=
  if n = some 1 then none else some (n.getD 0 - 1)

def countPreconditions (s : State) (p : Partition) (old new : AccountId) : Prop :=
  let d := p.definition
  let remove := s.definitionAssets d (p.key old)
  let insert := !(s.definitionAssets d (p.key new))
  (remove = true → ∃ n, s.counts d = some n ∧ n > 0) ∧
  (insert = true → ((if remove then decrement (s.counts d) else s.counts d).getD 0) < 2^64-1)

/-- The local projection of the true and false branches of `assets.remove` and the
unconditional `asset_metadata.remove` that follows. -/
def after (partitions : List Partition) (old new : AccountId) (p : Partition)
    (l : Ledger) (s : State) : State := Id.run do
  let src := p.key old
  let dst := p.key new
  let d := p.definition
  let mut state := {s with observedUnowned := s.observedUnowned || !s.observationOwned}
  if let some q := l.bal src then
    let other := partitions.filter (fun t => t.definition == d && t != p)
    let remaining := other.any fun t => (l.bal (t.key old)).isSome
    let stillNonzero := other.any fun t => (l.bal (t.key old)).any (· != 0)
    let assets := s.definitionAssets d
    let count := if assets src then decrement (s.counts d) else s.counts d
    let nonzero₁ := put (s.nonzero d) old stillNonzero
    state := {state with
      nonzero := put s.nonzero d (if q != 0 then put nonzero₁ new true else nonzero₁)
      holders := put s.holders d (put (if remaining then s.holders d else put (s.holders d) old false) new true)
      definitionAssets := put s.definitionAssets d (put (put assets src false) dst true)
      counts := put s.counts d (if !(assets dst) then some (count.getD 0 + 1) else count)}
    if let some domain := s.assetDefinitionDomains d then
      state := {state with byDomain := put s.byDomain domain (put (put (s.byDomain domain) src false) dst true)}
  if let some m := s.metadata src then
    state := {state with metadata := put (put s.metadata src none) dst (some m)}
  return state

def row (partitions : List Partition) (old new : AccountId) (p : Partition) : Prog State Unit := do
  let w ← view
  relocatePresent old new p
  setFam (after partitions old new p w.ledger w.fam)

theorem row_run (ps : List Partition) (old new : AccountId) (hne : old ≠ new)
    (p : Partition) (w : World State) (empty : w.ledger.bal (p.key new) = none) :
    (row ps old new p).run w = .ok ((), {w with
      ledger := afterRow old new p w.ledger
      fam := after ps old new p w.ledger w.fam}) := by
  simp [row,relocatePresent_run old new hne p w empty]

def rows (partitions : List Partition) (old new : AccountId) (snapshot : List Partition) : Prog State Unit :=
  seq (snapshot.map (row partitions old new))

theorem row_within (ps : List Partition) (old new : AccountId) (p : Partition) :
    (row ps old new p).Within Effects.transfers := by
  unfold row relocatePresent
  effects

theorem rows_within (ps : List Partition) (old new : AccountId) (snapshot : List Partition) :
    (rows ps old new snapshot).Within Effects.transfers := by
  apply Prog.Within.seq; intro op hop
  obtain ⟨p, _, rfl⟩ := List.mem_map.1 hop
  exact row_within ps old new p

theorem no_value_created (ps : List Partition) (old new : AccountId) (snapshot : List Partition)
    (w w' : World State) (run : (rows ps old new snapshot).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (rows_within ..).supply_eq rfl rfl rfl run

theorem metadata_moves_once (ps : List Partition) (old new : AccountId) (hne : old ≠ new)
    (p : Partition) (l : Ledger) (s : State) {m : List (String × String)} (hm : s.metadata (p.key old) = some m) :
    (after ps old new p l s).metadata (p.key new) = some m ∧
    (after ps old new p l s).metadata (p.key old) = none := by
  cases hq : l.bal (p.key old) <;> cases hd : s.assetDefinitionDomains p.definition <;>
    simp [after,hq,hd,hm,put,hne]

end Iroha.Isi.Account.Rekey.Indexes
