//! Projection of retained Soracles feed events into the `OracleReading` syscall result.
//!
//! Use the same words, outcome names and gas in the ledger and diagnostic hosts.
//! This projection alone does not enable a syscall or select a host profile.
use crate::{
    VMError,
    error::VmTrap,
    gas::{LEDGER_QUERY_GAS_BASE_SINGULAR, LEDGER_QUERY_GAS_PER_ITEM, ledger_query_gas_v1},
    host::{SyscallContext, preflight_reserved_syscall_gas},
    pointer_abi::PointerType,
    sum::{SumLayoutV1, allocate_words},
};
use iroha_data_model::{
    events::data::oracle::FeedEventRecord,
    oracle::{FeedConfigVersion, FeedEventOutcome},
};
use iroha_primitives::{bigint::BigInt, numeric::Numeric};
use ivm_abi::numeric_tlv::{encode_decimal, encode_envelope, encode_int};

/// Words of the flattened `kotodama::OracleReading` product.
pub const ORACLE_READING_WORDS: u64 = 7;

/// Contract-visible status of the newest retained event of one feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OracleReadingOutcome {
    /// The committee agreed on a value under the active feed configuration.
    Success,
    /// The committee agreed that every observation failed.
    Error,
    /// No valid observation arrived for the slot.
    Missing,
    /// The event succeeded under a configuration that is no longer active.
    Superseded,
    /// The event succeeded, but its value has more than 28 canonical fractional digits.
    Unrepresentable,
}
impl OracleReadingOutcome {
    /// Return the stable text that contracts compare against.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::Missing => "missing",
            Self::Superseded => "superseded",
            Self::Unrepresentable => "unrepresentable",
        }
    }
}

/// Exact contract-visible facts of the newest retained event of one feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OracleReading {
    /// Aggregated value, present exactly when `outcome` is [`OracleReadingOutcome::Success`].
    pub value: Option<Numeric>,
    /// Status of this event. An earlier success is never substituted.
    pub outcome: OracleReadingOutcome,
    /// Feed slot that the event aggregates.
    pub slot: u64,
    /// Time of the block that recorded the event, in Unix milliseconds.
    pub recorded_at_ms: u64,
    /// Block time of this execution minus `recorded_at_ms`.
    pub age_ms: u64,
    /// Feed configuration version under which the event was produced.
    pub config_version: u32,
    /// Number of success entries that the aggregation did not mark as outliers.
    pub inliers: u64,
}
impl OracleReading {
    /// Describe `record` for a call executing at `block_time_ms`.
    ///
    /// # Errors
    /// Traps when the event is dated after the block, because no trustworthy age exists then.
    pub fn project(
        active_version: FeedConfigVersion,
        record: &FeedEventRecord,
        block_time_ms: u64,
    ) -> Result<Self, VMError> {
        let event = &record.event;
        let age_ms = block_time_ms
            .checked_sub(record.recorded_at_ms)
            .ok_or(VMError::Trap(VmTrap::DecodeError))?;
        let (value, outcome, inliers) = match &event.outcome {
            FeedEventOutcome::Error(_) => (None, OracleReadingOutcome::Error, 0),
            FeedEventOutcome::Missing => (None, OracleReadingOutcome::Missing, 0),
            FeedEventOutcome::Success(success) => {
                let inliers = success
                    .entries
                    .iter()
                    .filter(|entry| !entry.outlier)
                    .count();
                let (value, outcome) = if event.feed_config_version != active_version {
                    (None, OracleReadingOutcome::Superseded)
                } else {
                    // The scale domain is the only possible refusal: every i128 mantissa fits.
                    match Numeric::try_new(success.value.mantissa, success.value.scale) {
                        Ok(value) => (Some(value), OracleReadingOutcome::Success),
                        Err(_) => (None, OracleReadingOutcome::Unrepresentable),
                    }
                };
                (value, outcome, u64::try_from(inliers).unwrap_or(u64::MAX))
            }
        };
        Ok(Self {
            value,
            outcome,
            slot: event.slot,
            recorded_at_ms: record.recorded_at_ms,
            age_ms,
            config_version: event.feed_config_version.0,
            inliers,
        })
    }

    /// Encode the pointer leaves in guest word order, without the optional value.
    fn encode_leaves(&self) -> Result<[Vec<u8>; 6], VMError> {
        let int = |value: u64| encode_int(&BigInt::from(value));
        Ok([
            encode_envelope(PointerType::Blob, self.outcome.as_str().as_bytes())?,
            int(self.slot)?,
            int(self.recorded_at_ms)?,
            int(self.age_ms)?,
            int(u64::from(self.config_version))?,
            int(self.inliers)?,
        ])
    }
}

/// Price one reading like any singular ledger query.
///
/// The feed lookup is one item and each examined success entry is another. Returned envelopes are
/// charged per byte.
#[must_use]
pub const fn oracle_reading_gas(examined_entries: u64, encoded_bytes: u64) -> u64 {
    ledger_query_gas_v1(
        LEDGER_QUERY_GAS_BASE_SINGULAR,
        LEDGER_QUERY_GAS_PER_ITEM,
        0,
        examined_entries.saturating_add(1),
        encoded_bytes,
    )
}

fn admit_gas(vm: &dyn SyscallContext, gas: u64) -> Result<(), VMError> {
    preflight_reserved_syscall_gas(vm, gas)?;
    if gas > vm.quote().remaining_gas() {
        return Err(VMError::Trap(VmTrap::OutOfGas));
    }
    Ok(())
}

/// Publish `Option<OracleReading>` in `r10` and return its gas.
///
/// `latest` is the active configuration version and newest retained event of a registered feed;
/// `None` covers both an unregistered feed and a feed without history. `block_time_ms` must be the
/// authenticated block time of this execution, never a time chosen by the transaction signer.
///
/// # Errors
/// Returns deterministic gas, taint and memory faults, and traps on an event dated after the
/// block. No failure publishes a partial result.
pub fn publish_latest_reading(
    vm: &mut dyn SyscallContext,
    latest: Option<(FeedConfigVersion, &FeedEventRecord)>,
    block_time_ms: u64,
) -> Result<u64, VMError> {
    vm.quote().ensure_public_register(10)?;
    let layout_error = |_| VMError::Trap(VmTrap::DecodeError);
    let layout = SumLayoutV1::option(ORACLE_READING_WORDS).map_err(layout_error)?;
    let entries = match latest.map(|(_, record)| &record.event.outcome) {
        Some(FeedEventOutcome::Success(success)) => {
            u64::try_from(success.entries.len()).unwrap_or(u64::MAX)
        }
        _ => 0,
    };
    // Admit the scan before doing it, then the output before allocating it.
    let scan_gas = oracle_reading_gas(entries, 0);
    admit_gas(vm, scan_gas)?;
    let Some((active_version, record)) = latest else {
        let handle = allocate_words(vm, layout, 0, &[])?;
        vm.write_register(10, handle)?;
        return Ok(scan_gas);
    };
    let reading = OracleReading::project(active_version, record, block_time_ms)?;
    let value = reading.value.as_ref().map(encode_decimal).transpose()?;
    let leaves = reading.encode_leaves()?;
    let lengths: Vec<usize> = value.iter().chain(&leaves).map(Vec::len).collect();
    let encoded_bytes = u64::try_from(lengths.iter().sum::<usize>()).unwrap_or(u64::MAX);
    let gas = oracle_reading_gas(entries, encoded_bytes);
    admit_gas(vm, gas)?;
    let value_layout = SumLayoutV1::option(1).map_err(layout_error)?;
    let reserved_heap = layout
        .allocation_bytes()
        .map_err(layout_error)?
        .saturating_add(value_layout.allocation_bytes().map_err(layout_error)?);
    vm.preflight_host_tlv_allocations_with_reserved_heap(&lengths, reserved_heap)?;
    let mut words = [0; ORACLE_READING_WORDS as usize];
    words[0] = match value {
        Some(value) => {
            let pointer = vm.alloc_encoded_host_tlv(&value)?;
            allocate_words(vm, value_layout, 1, &[pointer])?
        }
        None => allocate_words(vm, value_layout, 0, &[])?,
    };
    for (word, leaf) in words[1..].iter_mut().zip(&leaves) {
        *word = vm.alloc_encoded_host_tlv(leaf)?;
    }
    let handle = allocate_words(vm, layout, 1, &words)?;
    vm.write_register(10, handle)?;
    Ok(gas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IVM;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::oracle::{
        FeedError, FeedEvent, FeedId, FeedSuccess, ObservationErrorCode, ObservationValue,
        ReportEntry,
    };

    const NOW: u64 = 1_717_171_717_000;

    fn record(outcome: FeedEventOutcome) -> FeedEventRecord {
        FeedEventRecord {
            event: FeedEvent {
                feed_id: FeedId("xor_usd".parse().unwrap()),
                feed_config_version: FeedConfigVersion(3),
                slot: 42,
                request_hash: Hash::new(b"request"),
                outcome,
            },
            recorded_at_ms: NOW - 1_500,
            evidence_hashes: Vec::new(),
        }
    }
    fn success(mantissa: i128, scale: u32, outliers: &[bool]) -> FeedEventOutcome {
        let oracle_id = crate::mock_wsv::AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![7; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let value = ObservationValue::new(mantissa, scale);
        FeedEventOutcome::Success(FeedSuccess {
            value,
            entries: outliers
                .iter()
                .map(|outlier| ReportEntry {
                    oracle_id: oracle_id.clone(),
                    observation_hash: HashOf::from_untyped_unchecked(Hash::new(b"observation")),
                    value,
                    outlier: *outlier,
                })
                .collect(),
        })
    }
    fn project(outcome: FeedEventOutcome, active: u32) -> OracleReading {
        OracleReading::project(FeedConfigVersion(active), &record(outcome), NOW).unwrap()
    }

    #[test]
    fn projection_names_every_outcome_and_exposes_a_value_only_for_an_active_success() {
        let reading = project(success(123_450, 4, &[false, true, false]), 3);
        assert_eq!(reading.value, Some("12.345".parse().unwrap()));
        assert_eq!(reading.outcome.as_str(), "success");
        assert_eq!(reading.inliers, 2);
        assert_eq!((reading.slot, reading.config_version), (42, 3));
        assert_eq!(
            (reading.recorded_at_ms, reading.age_ms),
            (NOW - 1_500, 1_500)
        );

        let failure = FeedEventOutcome::Error(FeedError {
            code: ObservationErrorCode::ResourceUnavailable,
        });
        for (outcome, active, name, inliers) in [
            (failure.clone(), 3, "error", 0),
            // A failure stays a failure under every configuration.
            (failure, 4, "error", 0),
            (FeedEventOutcome::Missing, 3, "missing", 0),
            (success(1, 0, &[false]), 4, "superseded", 1),
            (success(1, 29, &[false]), 3, "unrepresentable", 1),
            (success(1, 29, &[false]), 4, "superseded", 1),
        ] {
            let reading = project(outcome, active);
            assert_eq!(reading.outcome.as_str(), name);
            assert_eq!(reading.value, None, "{name}");
            assert_eq!(reading.inliers, inliers, "{name}");
        }
    }

    #[test]
    fn projection_accepts_boundary_scales_and_does_not_judge_the_sign() {
        assert_eq!(
            project(success(10, 29, &[]), 3).value,
            Some(Numeric::try_new(1, 28).unwrap())
        );
        for mantissa in [i128::MIN, -1, 0, i128::MAX] {
            let reading = project(success(mantissa, 0, &[]), 3);
            assert_eq!(
                reading.value,
                Some(Numeric::try_new(mantissa, 0).unwrap()),
                "{mantissa}"
            );
        }
    }

    #[test]
    fn projection_refuses_an_event_dated_after_the_block() {
        let record = record(FeedEventOutcome::Missing);
        let at = |now| OracleReading::project(FeedConfigVersion(3), &record, now);
        assert_eq!(at(record.recorded_at_ms).unwrap().age_ms, 0);
        assert!(matches!(
            at(record.recorded_at_ms - 1),
            Err(VMError::Trap(VmTrap::DecodeError))
        ));
    }

    #[test]
    fn publication_writes_exact_words_and_charges_every_entry_and_byte() {
        let record = record(success(-25, 1, &[false, false, true]));
        let mut vm = IVM::new(100_000);
        vm.set_register(11, 71);
        let gas =
            publish_latest_reading(&mut vm, Some((FeedConfigVersion(3), &record)), NOW).unwrap();
        assert_eq!(vm.register(11), 71);
        let layout = SumLayoutV1::option(ORACLE_READING_WORDS).unwrap();
        let (some, words) = crate::sum::read_words(&vm, vm.register(10), layout).unwrap();
        assert!(some);
        let (has_value, value) =
            crate::sum::read_words(&vm, words[0], SumLayoutV1::option(1).unwrap()).unwrap();
        assert!(has_value);
        let expected = [
            encode_decimal(&"-2.5".parse().unwrap()).unwrap(),
            encode_envelope(PointerType::Blob, b"success").unwrap(),
            encode_int(&BigInt::from(42_u64)).unwrap(),
            encode_int(&BigInt::from(NOW - 1_500)).unwrap(),
            encode_int(&BigInt::from(1_500_u64)).unwrap(),
            encode_int(&BigInt::from(3_u64)).unwrap(),
            encode_int(&BigInt::from(2_u64)).unwrap(),
        ];
        let pointers = std::iter::once(value[0]).chain(words[1..].iter().copied());
        for (pointer, envelope) in pointers.zip(&expected) {
            let tlv = vm.validate_tlv(pointer).unwrap();
            assert_eq!(
                encode_envelope(tlv.type_id, tlv.payload).unwrap(),
                *envelope
            );
        }
        let bytes = expected.iter().map(|leaf| leaf.len() as u64).sum::<u64>();
        assert_eq!(gas, 1_000 + 250 * 4 + 2 * bytes);
    }

    #[test]
    fn absent_reading_is_none_and_insufficient_gas_publishes_nothing() {
        let layout = SumLayoutV1::option(ORACLE_READING_WORDS).unwrap();
        let mut vm = IVM::new(1_250);
        assert_eq!(publish_latest_reading(&mut vm, None, NOW).unwrap(), 1_250);
        assert_eq!(
            crate::sum::read_words(&vm, vm.register(10), layout).unwrap(),
            (false, Vec::new())
        );

        let record = record(success(1, 0, &[false]));
        let latest = Some((FeedConfigVersion(3), &record));
        let gas = publish_latest_reading(&mut IVM::new(100_000), latest, NOW).unwrap();
        for limit in [1_249, 1_499, gas - 1] {
            let mut vm = IVM::new(limit);
            vm.set_register(10, 7);
            let heap = vm.alloc_heap(0).unwrap();
            assert!(matches!(
                publish_latest_reading(&mut vm, latest, NOW),
                Err(VMError::Trap(VmTrap::OutOfGas))
            ));
            assert_eq!(vm.register(10), 7);
            assert_eq!(vm.alloc_heap(0).unwrap(), heap);
        }
        assert!(publish_latest_reading(&mut IVM::new(gas), latest, NOW).is_ok());
    }
}
