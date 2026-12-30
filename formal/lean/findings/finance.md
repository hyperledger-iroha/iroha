# Finance ISI findings

The Lean witnesses below concern the Finance models. Each finding gives the corresponding Rust implementation and the state or parameter values that distinguish the observed behavior from the intended property.

## A filled DeFi intent can violate the owner's terms

**Admission checked** on 2026-12-02 by `isi_findings::filled_defi_intent_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused settlement before it read an intent or evaluated the fill terms.

In a model execution, the owner submits an intent with minimum output 2 and deadline slot 1, then records a fill as the solver for output 1 at slot 2. Both instructions succeed. Settlement replaces the open metadata record with the terminal record. It checks that the output is positive and that the prior record is open, then stores the supplied amount and slot. The entry concerns what the record attests to. Neither instruction transfers assets. [Model witness](../Iroha/Isi/Finance/DefiIntents.lean#L97) · [Settlement](../../../crates/iroha_core/src/smartcontracts/isi/defi.rs#L193) · [Owner's terms](../../../crates/iroha_data_model/src/isi/defi.rs#L19)

**Proposed fix.** When the terminal status is filled, compare the amount and slot against the stored submission. Preserve the submitted terms or link the terminal record to an authenticated copy so the result can be audited.

## RWA merge skips the configured metadata size limit

**Admission checked** on 2026-12-02 by `isi_findings::rwa_merge_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused merge before it evaluated child metadata.

With a one-byte bound, one unfrozen parent with quantity 1, and a fresh child identifier, merging the unit into a child with metadata value `{}` succeeds. The successor contains the two-byte value. Registration applies the configured per-value limit. Merge passes payload metadata directly to the child constructor. [Model witness](../Iroha/Isi/Finance/RwaMetadataBound.lean#L33) · [Merge](../../../crates/iroha_core/src/smartcontracts/isi/rwa.rs#L456) · [Registration](../../../crates/iroha_core/src/smartcontracts/isi/rwa.rs#L185)

**Proposed fix.** Run the same per-value metadata check on the proposed child before changing any parent quantities.

## Reassigning a binding leaves its former UAID indexed

**Admission checked** on 2026-12-02 by `isi_findings::uaid_binding_record_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused the binding instruction before it could update either index.

An authorized provider records the same binding digest first for UAID 1 and then for UAID 2 with sufficient update spacing. Both model writes succeed. The old UAID still lists the digest, whose current record identifies UAID 2. The Rust lookup dereferences the index and applies the caller's filter without checking the requested UAID against the record. [Model witness](../Iroha/Isi/Finance/OracleBindings.lean#L130) · [Index update](../../../crates/iroha_core/src/smartcontracts/isi/oracle.rs#L2318) · [Lookup](../../../crates/iroha_core/src/smartcontracts/isi/oracle.rs#L2227)

**Proposed fix.** On reassignment, remove the digest from the former UAID and remove an emptied index row in the same transaction. Have the lookup check the record's UAID as well.

## The even-sample oracle median can lie outside the sample range

**Admission checked** on 2026-12-02 by `isi_findings::oracle_aggregation_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused aggregation before it computed a median.

Two identical signed observations of `2^126` have model median `2^126 − 1`. The Rust midpoint saturates their signed 128-bit sum before dividing by two. The computed result is smaller than either observation. [Model witness](../Iroha/Isi/Finance/OracleAggregationMath.lean#L29) · [Median](../../../crates/iroha_data_model/src/oracle/mod.rs#L2585)

**Proposed fix.** Compute the midpoint without overflowing the signed sum, preserving the intended rounding rule for negative values. Test equal observations and opposite-sign observations at both ends of the range.

## Reduced dispute resolution requests a penalty that the verifier rejects

**Admission checked** on 2026-12-02 by `isi_findings::reduced_oracle_dispute_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused resolution before it computed or verified a penalty.

With an error penalty of 1 and an outlier penalty of 2, reduced resolution asks for 1 with the `Dispute` tag. The model proves this monetary leg rejects any positive error penalty different from the outlier penalty. The Rust capability verifier prices `Dispute` at the outlier amount. A resolution reaching this leg stops before refunding the challenger. [Model witness](../Iroha/Isi/Finance/OracleDisputes.lean#L133) · [Resolution](../../../crates/iroha_core/src/smartcontracts/isi/oracle.rs#L1620) · [Capability pricing](../../../crates/iroha_core/src/smartcontracts/isi/asset.rs#L4558)

**Proposed fix.** Give reduced resolutions a penalty purpose with one agreed price in both the constructor and verifier. Exercise the resolution with distinct, positive configured prices.

## Oracle distance depends on signed-overflow handling

**Admission checked** on 2026-12-02 by `isi_findings::oracle_aggregation_is_outside_initial_admission` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused aggregation before the distance calculation.

For three mantissas consisting of the minimum signed 128-bit value and two copies of the maximum, the median is the maximum. The exact distance from the minimum to this median is `2^128 − 1`. The model of checked subtraction has no normal result. The model of wrapping subtraction produces distance 1. Both outlier policies in Rust subtract signed mantissas before taking the absolute value. [Model witness](../Iroha/Isi/Finance/OracleDistance.lean#L10) · [Outlier comparisons](../../../crates/iroha_data_model/src/oracle/mod.rs#L2716)

**Proposed fix.** Compute deviations with unsigned absolute difference and use a common unsigned domain for threshold comparisons. Preserve an explicit saturation or rounding rule when calculating the median absolute deviation. Run the signed-endpoint case under both overflow configurations.
