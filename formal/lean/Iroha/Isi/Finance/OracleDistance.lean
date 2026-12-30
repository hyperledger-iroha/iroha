import Iroha.Isi.Finance.OracleAggregationMath

/-! Signed endpoint subtraction in the outlier test at
`crates/iroha_data_model/src/oracle/mod.rs::aggregate_observations`.
Both endpoints and the median are representable signed 128-bit integers. -/
namespace Iroha.Isi.Finance.Oracle.Money

/-- Checked signed subtraction has no normal return. Wrapping subtraction puts the two
extreme mantissas one unit apart. Their mathematical distance spans the entire interval. -/
theorem distance_overflow_counterexample :
    medianValue [lo128,hi128,hi128] = .ok hi128 ∧
    deviation true lo128 hi128 = .error .closed ∧
    deviation false lo128 hi128 = .ok 1 ∧
    (lo128-hi128).natAbs = 2^128-1 := by
  exact ⟨rfl,rfl,rfl,rfl⟩

end Iroha.Isi.Finance.Oracle.Money
