import FastpqFundedCharge

/-! Check every scale pair at the 511-bit ledger maximum and the last
representable and first unrepresentable values at every witness scale.
Exercise the allocation counter around its last representable write. -/
set_option exponentiation.threshold 608
open Fastpq.Security.FundedUnits
open Fastpq.Security.QuantityWords (units Digit)
open Fastpq.Security.FundedCharge (bill)

example : bill (2^64-1) 3 (2^64-4) = .ok (2^64-1) := by rfl
example : bill (2^64-1) 4 (2^64-4) = .error ⟨.overflow,2^64-1⟩ := by rfl
example : bill (2^64-2) 4 (2^64-4) = .error ⟨.limit,2^64-1⟩ := by rfl
example : bill 0 3 0 = .error ⟨.limit,1⟩ := by rfl

def check : IO Unit := do
  let last : Digit := 2147483647
  let large := List.replicate 15 (4294967295 : Digit) ++ [last]
  let mut count := 0
  for s in List.finRange 29 do
    for t in List.finRange 29 do
      let n := (2^511-1) * factor s
      let observed := fromQuantity large s t
      unless observed == normalize t n && observed.isSome == (s.val ≤ t.val) do
        throw (IO.userError "quantity mismatch")
      if let some u := observed then
        unless units u == (2^511 - 1)*10^(t.val - s.val) do
          throw (IO.userError "wrong output")
      count := count + 1
    unless (normalize s ((2^608 - 1) * factor s)).isSome && (normalize s (2^608 * factor s)).isNone do
      throw (IO.userError "608-bit boundary")
  IO.println s!"{count} scale pairs and 29 overflow boundaries passed"
#eval check
