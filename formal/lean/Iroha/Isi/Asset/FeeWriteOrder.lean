import Iroha.Isi.Asset.Checked

/-! Local post-values at the two absolute assignment ports in retail_fee::finalize.
This is an arithmetic observation of the Rust write order, separate from the family program's
Core ledger movements. It makes no claim about acceptance by later transaction or block stages. -/
namespace Iroha.Isi.Asset.Payment

/-- Given the two pre-write observations, return the last value written to a queried key.
The two checks are the Rust u64 minor-unit debit/credit bounds. -/
def assignedAt (payer treasury query : AssetKey) (before : AssetKey → Nat) (fee : Nat) :
    Option Nat :=
  if before payer < fee || 2^64 ≤ before treasury + fee then none
  else some (if query = treasury then before treasury + fee
    else if query = payer then before payer - fee else before query)

/-- Even with funded, representable inputs, the second assignment to a shared key yields a gain.
The exact-key self movement in the shared ledger has zero net change. -/
theorem fee_key_alias_counterexample (k : AssetKey) (before : AssetKey → Nat) (fee : Nat)
    (positive : 0 < fee) (liquid : fee ≤ before k) (fits : before k + fee < 2^64) :
    assignedAt k k k before fee = some (before k + fee) ∧
    assignedAt k k k before fee ≠ some (before k) := by
  have n₁ := Nat.not_lt.mpr liquid
  have n₂ := Nat.not_le.mpr fits
  simp [assignedAt,n₁,n₂,Nat.ne_of_gt positive]

theorem disjoint_fee_writes_conserve (p t : AssetKey) (b : AssetKey → Nat) (fee : Nat)
    (separate : p ≠ t) (liquid : fee ≤ b p) (fits : b t + fee < 2^64) :
    assignedAt p t p b fee = some (b p - fee) ∧
    assignedAt p t t b fee = some (b t + fee) ∧
    (b p - fee) + (b t + fee) = b p + b t := by
  simp [assignedAt,separate,Nat.not_lt.mpr liquid,Nat.not_le.mpr fits]
  omega

end Iroha.Isi.Asset.Payment
