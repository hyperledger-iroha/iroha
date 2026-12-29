import FastpqFundedPair
import FastpqFundedIntervals

/-! The first two fresh keys of the interval table use exactly the paths
and work limits computed by the one- and two-slot funded arena. In the
two-key case the caller supplies the first two *distinct* sorted byte keys.
Their 32-bit bases may coincide. The table is observed through lookups, so
a missing lookup or a rejected allocation yields no pair. -/
namespace Fastpq.Security.FundedStart
open NoritoProof (Bytes)
open FundedIntervals (Table empty place candidate top distance upper)
open FundedPair (cost second)
set_option maxHeartbeats 700000
set_option maxRecDepth 8192

def single (cap : Nat) (x : Bytes) (a : UInt32) : Option UInt32 := do
  let t ← place empty x a 1 cap
  let p ← t.path x
  return p.toUInt32

def pair (cap : Nat) (x y : Bytes) (a b : UInt32) : Option (UInt32 × UInt32) := do
  let first ← place empty x a 2 cap
  let t ← place first y b 2 cap
  let p ← t.path x
  let q ← t.path y
  return (p.toUInt32,q.toUInt32)

def singleton (x : Bytes) (a : UInt32) := FundedIntervals.insert empty x a.toNat 3

def both (x y : Bytes) (a b : UInt32) :=
  FundedIntervals.insert (singleton x a) y (second a b).toNat (cost a b - 3)

theorem first (cap count : Nat) (x : Bytes) (a : UInt32) (positive : 0 < count) :
    place empty x a count cap = if 3 ≤ cap then some (singleton x a) else none := by
  simp [place, singleton, candidate, empty, distance, positive]

private theorem advance (a : UInt32) (h : a ≠ 4294967295) :
    a.toNat < top ∧ (a + 1).toNat = a.toNat + 1 := by
  have fit := a.toNat_lt
  rw [Ne, ← UInt32.toNat_inj] at h
  change a.toNat ≠ 4294967295 at h
  change a.toNat < 4294967296 at fit
  unfold top
  constructor
  · omega
  · rw [UInt32.toNat_add, UInt32.toNat_one, Nat.mod_eq_of_lt (by omega)]

theorem next (cap : Nat) (x y : Bytes) (a b : UInt32) (ne : x ≠ y) :
    place (singleton x a) y b 2 cap =
      if cost a b ≤ cap then some (both x y a b) else none := by
  have missing : (singleton x a).path y = none := by
    simp [singleton, FundedIntervals.insert, empty, Ne.symm ne]
  simp only [place, missing, Option.isSome_none, Bool.false_eq_true, ↓reduceIte]
  by_cases eq : a = b
  · subst b
    by_cases last : a = 4294967295
    · subst a
      have wrapped : candidate (singleton x 4294967295) (4294967295 : UInt32).toNat =
          some (0,4) := by rfl
      rw [wrapped]
      let ok := some (both x y 4294967295 4294967295)
      change (if 1 < 2 ∧ 7 ≤ cap ∧ 7 < 2^64 then ok else none) =
        (if 7 ≤ cap then ok else none)
      simp
    · obtain ⟨lt, add⟩ := advance a last
      simp [candidate, singleton, both, FundedIntervals.insert, empty, upper, distance, cost, second,
        last, lt, add]
  · have diff : b.toNat ≠ a.toNat := mt UInt32.toNat_inj.mp (Ne.symm eq)
    simp [candidate, singleton, both, FundedIntervals.insert, empty, distance, cost, second, eq, diff]

theorem first_two (cap : Nat) (x y : Bytes) (a b : UInt32) (ne : x ≠ y) :
    (place empty x a 2 cap).bind (fun t => place t y b 2 cap) =
      if cost a b ≤ cap then some (both x y a b) else none := by
  rw [first _ _ _ _ (by decide)]
  by_cases funded : 3 ≤ cap
  · simp [funded, next cap x y a b ne]
  · have low : ¬cost a b ≤ cap := by unfold cost; split <;> omega
    simp [funded, low]

theorem paths (x y : Bytes) (a b : UInt32) (ne : x ≠ y) :
    (both x y a b).path x = some a.toNat ∧
    (both x y a b).path y = some (second a b).toNat ∧
    (both x y a b).steps = cost a b := by
  simp [both, singleton, FundedIntervals.insert, ne, empty]
  unfold cost; split <;> rfl

theorem single_eq (cap : Nat) (x : Bytes) (a : UInt32) :
    single cap x a = FundedPair.single cap a := by
  rw [FundedPair.single_eq, single, first _ _ _ _ (by decide)]
  by_cases h : 3 ≤ cap <;>
    simp [h, singleton, FundedIntervals.insert, Nat.toUInt32]

theorem pair_eq (cap : Nat) (x y : Bytes) (a b : UInt32) (ne : x ≠ y) :
    pair cap x y a b = FundedPair.pair cap a b := by
  obtain ⟨p,q,_⟩ := paths x y a b ne
  rw [FundedPair.pair_eq, pair, first _ _ _ _ (by decide)]
  by_cases h : 3 ≤ cap
  · by_cases k : cost a b ≤ cap <;>
      simp [h, next cap x y a b ne, k, p, q, Nat.toUInt32]
  · have low : ¬cost a b ≤ cap := by unfold cost; split <;> omega
    simp [h,low]

end Fastpq.Security.FundedStart
