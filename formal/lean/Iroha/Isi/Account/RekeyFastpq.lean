import Iroha.Isi.Asset.NumericTranscriptQuota
import Iroha.Isi.Account.AliasDirectory

/-! Capacity preflight on both governance source profiles. Every retained lock is counted,
including a zero amount or an overdue release. Opaque lengths measure the canonical Norito
frames of the actual identities and transcript. The counts and capacities are computed here. -/
namespace Iroha.Isi.Account.Rekey.Fastpq
open Iroha.Isi.Asset.Transcript (Usage Delta Occurrence measure)
open Iroha.Isi.Account.Alias (Check check need readResult readResult_ok readResult_within)

structure Profile where
  bound : Usage
  count : UInt32

structure Lock where
  owner : AccountId
  escrow : AccountId
  definition : AssetDefId

abbrev Group := List (AccountId × Lock)

structure Codec extends Iroha.Isi.Asset.Transcript.Codec where
  accountBytes : AccountId → Option Nat
  definitionBytes : AssetDefId → Option Nat
  releaseShapeHash : Nat

structure State where
  frozen : Profile
  current : Profile
  groups : List Group

def fitsWidths (u : Usage) : Bool :=
  u.entries < 2^32 && u.occurrences < 2^32 && u.deltas < 2^32 &&
    u.input < 2^64 && u.largest < 2^64 && u.total < 2^64

def reservation (p : Profile) : Check Usage := do
  check (p.count != 0)
  let u := p.bound
  check (u.entries != 0 && u.occurrences != 0 && u.deltas ≥ u.occurrences && u.input != 0 &&
    u.largest != 0 && u.total ≥ u.largest)
  check (u.entries == 1 && u.deltas*2 < 2^32 && u.largest == u.total)
  let n := p.count.toNat
  let total : Usage := ⟨u.entries*n,u.occurrences*n,u.deltas*n,u.input*n,u.largest,u.total*n⟩
  check (fitsWidths total) .arithmetic
  return total

def future (c : Codec) (bound : Usage) (owner : AccountId) (row : Lock) : Check Usage := do
  let ownerLen ← need (c.accountBytes owner) .malformed
  let escrowLen ← need (c.accountBytes row.escrow) .malformed
  let defLen ← need (c.definitionBytes row.definition) .malformed
  check (ownerLen+escrowLen+defLen < 2^64) .arithmetic
  check (ownerLen+escrowLen+defLen ≤ bound.input)
  let q := maxMantissa
  let d : Delta := ⟨row.escrow,owner,row.definition,q,q,q,q,q,0,0⟩
  let h := c.releaseShapeHash
  let t : Occurrence := ⟨h,[d],h,some h⟩
  measure c.toCodec bound h [t]

def validate (c : Codec) (p : Profile) (groups : List Group) (old new : AccountId) : Check Unit := do
  let ceiling ← reservation p
  let mut count := 0
  let mut used : Usage := {}
  for locks in groups do
    check (!locks.isEmpty)
    check (old == new || !locks.any (·.1 == old) || !locks.any (·.1 == new))
    for (key,row) in locks do
      check (key == row.owner)
      count := count+1
      check (count < 2^32) .arithmetic
      check (count ≤ p.count.toNat)
      let release ← future c p.bound (if key = old then new else key) row
      used := used.combine release
      check (fitsWidths used) .arithmetic
      check (used.fits ceiling)
  return ()

def exec (c : Codec) (old new : AccountId) : Prog State Unit := do
  let w ← view
  readResult (validate c w.fam.frozen w.fam.groups old new)
  readResult (validate c w.fam.current w.fam.groups old new)

theorem exec_ok (c : Codec) (old new : AccountId) (w z : World State) :
    (exec c old new).run w = .ok ((),z) ↔ validate c w.fam.frozen w.fam.groups old new = .ok () ∧
      validate c w.fam.current w.fam.groups old new = .ok () ∧ z = w := by
  have hu (x : Check Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by
    constructor
    · rintro ⟨⟨⟩,h⟩; exact h
    · exact fun h => ⟨(),h⟩
  isi_ok [exec,readResult_ok,hu]

theorem exec_within (c : Codec) (old new : AccountId) : (exec c old new).Within Effects.none := by
  unfold exec
  effects [readResult_within]

end Iroha.Isi.Account.Rekey.Fastpq
