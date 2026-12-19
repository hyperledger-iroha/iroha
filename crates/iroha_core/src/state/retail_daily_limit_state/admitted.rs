//! The executing World retains both heap-backed leaves of a first-release DAY policy.
//! Usage rows retain their original tuple identity and admitted native digits.
//! Inline commitments require no controller reconstruction. An exception roster is
//! invalid in this release, but its entire ordered sequence must still be checked.

use super::*;
use crate::execution_attempt::{ExecutionAttemptError, policy_decode_pool};
use iroha_allocation::{AllocationBudget, AllocationCharge, AllocatorRefusal, ChargedBufferError};
use iroha_crypto::{
    ChargedPublicKey, PreparedPublicKeyDecode, PublicKey, PublicKeyDecodeAdmissionError,
};
use iroha_data_model::asset::retail_daily_limit::RetailInstitutionalExceptionV1;
use iroha_primitives::numeric::{
    ChargedQuantity, PreparedQuantityDecode, QuantityDecodeAdmissionError,
};
use norito::{
    CanonicalDecodeControlError as Control,
    core::{
        CanonicalField, DecodeField, DecodeIntoError, Encoder, FieldDestination,
        OwnedPreparedDecodeError, PreparedDecodeError, PreparedDecodeScopeError,
        PreparedDecodeWorkspace, PreparedRecordDestination, SerializePayload,
    },
};

#[path = "identity.rs"]
mod identity;
pub(crate) use identity::AdmittedIdentity;
pub(super) use identity::read_identity;

/// Immutable, move-only policy. Drop the canonical graph before returning either charge.
#[derive(Debug)]
pub(crate) struct AdmittedPolicy {
    value: RetailDailyLimitPolicyV1,
    _charges: [AllocationCharge; 2],
}
impl std::borrow::Borrow<RetailDailyLimitPolicyV1> for AdmittedPolicy {
    fn borrow(&self) -> &RetailDailyLimitPolicyV1 {
        &self.value
    }
}
impl std::ops::Deref for AdmittedPolicy {
    type Target = RetailDailyLimitPolicyV1;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}
impl PartialEq for AdmittedPolicy {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl Eq for AdmittedPolicy {}

#[derive(Debug, thiserror::Error)]
enum LeafError {
    #[error(transparent)]
    Allocation(#[from] ChargedBufferError),
    #[error("incomplete retail DAY destination")]
    Incomplete,
}
type Leaf = DecodeIntoError<LeafError>;
type Refusal = OwnedPreparedDecodeError<LeafError>;

struct Destination<'a> {
    pool: &'a AllocationBudget,
    definition: Option<AssetDefinitionId>,
    space: Option<DataSpaceId>,
    revision: Option<u64>,
    cap: Option<ChargedQuantity>,
    issuer: Option<AccountId>,
    key: Option<ChargedPublicKey>,
    monetary: Option<AccountId>,
    reserve: Option<AccountId>,
    complete: Option<AdmittedPolicy>,
}

impl FieldDestination for Destination<'_> {
    type Error = LeafError;
}

impl PreparedRecordDestination<RetailDailyLimitPolicyV1> for Destination<'_> {
    fn reset(&mut self) {
        self.complete = None;
    }
}
impl SerializePayload for Destination<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
        self.complete
            .as_ref()
            .ok_or(norito::Error::LengthMismatch)?
            .value
            .serialize(writer)
    }
}

macro_rules! inline {
    ($index:literal, $name:ident, $ty:ty) => {
        impl DecodeField<$index, $ty> for Destination<'_> {
            type Value = ();
            fn decode_field(&mut self, field: CanonicalField<'_, $ty>) -> Result<(), Leaf> {
                self.$name = Some(field.decode_owned()?);
                Ok(())
            }
        }
    };
}
inline!(0, definition, AssetDefinitionId);
inline!(1, space, DataSpaceId);
inline!(2, revision, u64);
inline!(4, issuer, AccountId);
inline!(6, monetary, AccountId);
inline!(7, reserve, AccountId);

fn quantity(bytes: &[u8], pool: &AllocationBudget) -> Result<ChargedQuantity, Leaf> {
    PreparedQuantityDecode::try_decode_payload(bytes, pool).map_err(|error| match error {
        QuantityDecodeAdmissionError::Codec(error) => Leaf::Codec(error),
        QuantityDecodeAdmissionError::Allocation(original) => Leaf::Destination(original.into()),
        QuantityDecodeAdmissionError::Incomplete => Leaf::Destination(LeafError::Incomplete),
    })
}

impl DecodeField<3, Quantity> for Destination<'_> {
    type Value = ();
    fn decode_field(&mut self, field: CanonicalField<'_, Quantity>) -> Result<(), Leaf> {
        self.cap = Some(field.with_payload(|bytes| quantity(bytes, self.pool))?);
        Ok(())
    }
}

impl DecodeField<5, PublicKey> for Destination<'_> {
    type Value = ();
    fn decode_field(&mut self, field: CanonicalField<'_, PublicKey>) -> Result<(), Leaf> {
        self.key = Some(field.with_payload(|bytes| {
            PreparedPublicKeyDecode::try_decode_payload(bytes, self.pool).map_err(|error| {
                match error {
                    PublicKeyDecodeAdmissionError::Codec(error) => Leaf::Codec(error),
                    PublicKeyDecodeAdmissionError::Allocation(original) => {
                        Leaf::Destination(original.into())
                    }
                }
            })
        })?);
        Ok(())
    }
}

impl DecodeField<8, BTreeSet<RetailInstitutionalExceptionV1>> for Destination<'_> {
    type Value = ();
    #[allow(unsafe_code)]
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, BTreeSet<RetailInstitutionalExceptionV1>>,
    ) -> Result<(), Leaf> {
        let roster =
            field.decode_ordered_set(self.pool, |entry| Ok::<_, Leaf>(entry.decode_owned()?))?;
        if !roster.as_slice().is_empty() {
            return Err(norito::Error::InvalidValue {
                context: "retail DAY first-release exception roster",
            }
            .into());
        }
        let missing = || Leaf::Destination(LeafError::Incomplete);
        let definition = self.definition.take().ok_or_else(missing)?;
        let space = self.space.take().ok_or_else(missing)?;
        let revision = self.revision.take().ok_or_else(missing)?;
        let issuer = self.issuer.take().ok_or_else(missing)?;
        let monetary = self.monetary.take().ok_or_else(missing)?;
        let reserve = self.reserve.take().ok_or_else(missing)?;
        let cap = self.cap.take().ok_or_else(missing)?;
        let key = self.key.take().ok_or_else(missing)?;
        // SAFETY: no fallible operation separates these moves from the immutable
        // owner. The canonical policy retains the exact backing of both leaves,
        // cannot be mutated or taken out, and drops before the two charges.
        let (daily_cap, cap_charge) = unsafe { cap.into_allocation_parts() };
        // SAFETY: the key has the same custody and drop order as the cap above.
        let (identity_issuer_public_key, key_charge) = unsafe { key.into_allocation_parts() };
        self.complete = Some(AdmittedPolicy {
            value: RetailDailyLimitPolicyV1 {
                asset_definition_id: definition,
                physical_dataspace: space,
                revision,
                daily_cap,
                identity_issuer: issuer,
                identity_issuer_public_key,
                monetary_issuer_account: monetary,
                reserve_account: reserve,
                institutional_exceptions: BTreeSet::new(),
            },
            _charges: [cap_charge, key_charge],
        });
        Ok(())
    }
}

fn decode_record<T, D>(
    bytes: &[u8],
    pool: &AllocationBudget,
    workspace: Option<&mut PreparedDecodeWorkspace>,
    destination: &mut D,
) -> Result<(), Refusal>
where
    T: norito::NoritoSerialize + norito::core::DecodeRecordFields<D>,
    D: PreparedRecordDestination<T, Error = LeafError>,
{
    let limits = norito::canonical_decode_limits(bytes.len());
    if let Some(original) = workspace {
        if !original.belongs_to(pool) {
            norito::validate_canonical_header(bytes)
                .map_err(|error| Refusal::Decode(PreparedDecodeError::Codec(error)))?;
            return Err(Refusal::Decode(PreparedDecodeError::Scope(
                PreparedDecodeScopeError::ForeignPool,
            )));
        }
        original
            .decode_canonical_into::<T, _>(bytes, limits, destination)
            .map_err(Refusal::Decode)?;
    } else {
        PreparedDecodeWorkspace::decode_canonical_into_with_owned_controls::<T, _>(
            bytes,
            limits,
            pool,
            &mut None,
            destination,
        )?;
    }
    Ok(())
}

fn decode(
    bytes: &[u8],
    pool: &AllocationBudget,
    workspace: Option<&mut PreparedDecodeWorkspace>,
) -> Result<AdmittedPolicy, Refusal> {
    let mut destination = Destination {
        pool,
        definition: None,
        space: None,
        revision: None,
        cap: None,
        issuer: None,
        key: None,
        monetary: None,
        reserve: None,
        complete: None,
    };
    decode_record::<RetailDailyLimitPolicyV1, _>(bytes, pool, workspace, &mut destination)?;
    destination
        .complete
        .ok_or(Refusal::Decode(PreparedDecodeError::Destination(
            LeafError::Incomplete,
        )))
}

fn refusal(
    owner: &WorldTransaction<'_, '_>,
    kind: &'static str,
    error: Refusal,
) -> InstructionExecutionError {
    let control = match error {
        Refusal::Admission(error) => Control::Admission(error),
        Refusal::Decode(PreparedDecodeError::Scope(error)) => Control::Scope(error),
        Refusal::Decode(PreparedDecodeError::Codec(error)) => Control::Decode(error),
        Refusal::Decode(PreparedDecodeError::Destination(error)) => {
            let cause = match error {
                LeafError::Allocation(ChargedBufferError::Admission(original)) => original.into(),
                LeafError::Allocation(original @ ChargedBufferError::Allocator { .. }) => {
                    AllocatorRefusal::try_from(original)
                        .expect("physical policy leaf refusal")
                        .into()
                }
                LeafError::Incomplete => {
                    ivm::error::ExecutionDeferral::LocalInvariantViolation.into()
                }
            };
            return owner
                .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(cause));
        }
    };
    ReadError::Decode {
        kind,
        error: control,
    }
    .into_instruction(owner)
}

pub(super) fn read(
    owner: &WorldTransaction<'_, '_>,
    bytes: &[u8],
) -> Result<AdmittedPolicy, InstructionExecutionError> {
    read_with(owner, bytes, "policy", decode)
}

fn read_with<T>(
    owner: &WorldTransaction<'_, '_>,
    bytes: &[u8],
    kind: &'static str,
    decode: impl FnOnce(
        &[u8],
        &AllocationBudget,
        Option<&mut PreparedDecodeWorkspace>,
    ) -> Result<T, Refusal>,
) -> Result<T, InstructionExecutionError> {
    let pool = policy_decode_pool(owner);
    let result = if let Some(controls) = owner.policy_decode_controls.as_ref() {
        controls.with_workspace(|workspace| decode(bytes, &pool, Some(workspace)), &pool)
    } else {
        decode(bytes, &pool, None)
    };
    result.map_err(|error| refusal(owner, kind, error))
}

type UsageRow = (RetailDailyUsageKeyV1, Quantity);

struct Usage<'a> {
    pool: &'a AllocationBudget,
    valid: bool,
    row: Option<(RetailDailyUsageKeyV1, ChargedQuantity)>,
}

impl FieldDestination for Usage<'_> {
    type Error = LeafError;
}
impl PreparedRecordDestination<UsageRow> for Usage<'_> {
    fn reset(&mut self) {
        self.valid = false;
    }
}
impl SerializePayload for Usage<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
        use norito::core::PayloadRef;
        let (key, amount) = self
            .row
            .as_ref()
            .filter(|_| self.valid)
            .ok_or(norito::Error::LengthMismatch)?;
        (PayloadRef(key), PayloadRef(amount.get())).serialize(writer)
    }
}

// Keep the original tuple's length charges and child-depth checks. The key is
// inline. The last child borrows the exact span until its charged destination
// is filled, before the enclosing tuple's final framing and canonical comparison.
struct InlineKey(RetailDailyUsageKeyV1);
impl<'a> norito::core::DecodeFromSlice<'a> for InlineKey {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::Error> {
        use norito::core::{Archived, DeserializePayload, with_payload_ctx};
        let key = with_payload_ctx(bytes, || {
            RetailDailyUsageKeyV1::try_deserialize(Archived::start_of(bytes))
        })?;
        Ok((Self(key), bytes.len()))
    }
}

struct AmountSpan<'a>(&'a [u8]);
impl<'a> norito::core::DecodeFromSlice<'a> for AmountSpan<'a> {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::Error> {
        Ok((Self(bytes), bytes.len()))
    }
}

impl norito::core::DecodeRecordFields<Usage<'_>> for UsageRow {
    type Values = ();
    fn decode_fields(bytes: &[u8], destination: &mut Usage<'_>) -> Result<((), usize), Leaf> {
        use norito::core::{DecodeFromSlice, with_decode_depth_scope, with_payload_ctx};
        let ((InlineKey(key), AmountSpan(payload)), used) =
            <(InlineKey, AmountSpan<'_>)>::decode_from_slice(bytes)?;
        let amount = with_decode_depth_scope(|| {
            Ok(with_payload_ctx(payload, || {
                quantity(payload, destination.pool)
            }))
        })??;
        destination.row = Some((key, amount));
        destination.valid = true;
        Ok(((), used))
    }
}

fn decode_usage(
    bytes: &[u8],
    pool: &AllocationBudget,
    workspace: Option<&mut PreparedDecodeWorkspace>,
) -> Result<(RetailDailyUsageKeyV1, QuantityAccumulator), Refusal> {
    let mut destination = Usage {
        pool,
        valid: false,
        row: None,
    };
    decode_record::<UsageRow, _>(bytes, pool, workspace, &mut destination)?;
    let (key, amount) =
        destination
            .row
            .ok_or(Refusal::Decode(PreparedDecodeError::Destination(
                LeafError::Incomplete,
            )))?;
    // The prepared digits and charge retire together. The plan retains only
    // an inline value for the final State recheck.
    Ok((key, QuantityAccumulator::from_quantity(amount.get())))
}

pub(super) fn read_usage(
    owner: &WorldTransaction<'_, '_>,
    bytes: &[u8],
) -> Result<(RetailDailyUsageKeyV1, QuantityAccumulator), InstructionExecutionError> {
    read_with(owner, bytes, "usage", decode_usage)
}

/// A prepared usage write owns its canonical pair and exact native digits.
/// Generic smart-contract State owns the encoded path and bytes after insertion.
#[derive(Debug)]
pub(crate) struct AdmittedUsage {
    row: UsageRow,
    _charge: AllocationCharge,
}
impl PartialEq for AdmittedUsage {
    fn eq(&self, other: &Self) -> bool {
        self.row == other.row
    }
}
impl Eq for AdmittedUsage {}

impl AdmittedUsage {
    #[allow(unsafe_code)]
    pub(crate) fn prepare(
        owner: &WorldTransaction<'_, '_>,
        key: RetailDailyUsageKeyV1,
        amount: QuantityAccumulator,
    ) -> Result<Self, InstructionExecutionError> {
        let pool = policy_decode_pool(owner);
        let value = ChargedQuantity::try_from_accumulator(amount, &pool).map_err(|error| {
            refusal(
                owner,
                "usage",
                Refusal::Decode(PreparedDecodeError::Destination(error.into())),
            )
        })?;
        // SAFETY: this infallible move pairs the same immutable digits and
        // charge until drop. The exact tuple is destroyed before its charge.
        let (amount, charge) = unsafe { value.into_allocation_parts() };
        Ok(Self {
            row: (key, amount),
            _charge: charge,
        })
    }

    pub(crate) fn key(&self) -> &RetailDailyUsageKeyV1 {
        &self.row.0
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>, String> {
        if self.row.1.is_zero() {
            return Err("retail DAY usage must be positive".to_owned());
        }
        norito::encode_canonical(&self.row)
            .map_err(|error| format!("cannot encode retail DAY usage: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::snapshot_fixture;
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::header;

    #[test]
    fn sccp_retail_usage_keeps_tuple_limits_and_exact_original_digits() {
        let (_, policy, _) = snapshot_fixture();
        let key = RetailDailyUsageKeyV1 {
            asset_definition_id: policy.asset_definition_id,
            physical_dataspace: policy.physical_dataspace,
            identity: iroha_data_model::asset::RetailIdentityCommitmentV1 { digest: [7; 32] },
            utc_day_start_ms: DAY_MS,
        };
        let pool = AllocationBudget::new(1 << 20);
        let mut reservation = pool
            .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
            .unwrap();
        let mut controls =
            PreparedDecodeWorkspace::from_reservation(&pool, &mut reservation).unwrap();
        let baseline = pool.reserved_bytes();
        for amount in [
            Quantity::zero(),
            Quantity::one(),
            "18446744073709551616.25".parse().unwrap(),
        ] {
            let row = (key.clone(), amount);
            let bytes = norito::encode_canonical(&row).unwrap();
            let limits = norito::canonical_decode_limits(bytes.len());
            let (ordinary, nominal) = norito::core::with_decode_limits_measured(limits, || {
                controls.decode_canonical::<UsageRow>(&bytes, limits)
            });
            assert_eq!(ordinary.unwrap(), row);
            let (actual, work) = norito::core::with_decode_limits_measured(limits, || {
                decode_usage(&bytes, &pool, Some(&mut controls))
            });
            assert_eq!(work, nominal);
            let expected = (key.clone(), QuantityAccumulator::from_quantity(&row.1));
            assert_eq!(actual.unwrap(), expected);
            assert_eq!(decode_usage(&bytes, &pool, None).unwrap(), expected);
            assert_eq!(pool.reserved_bytes(), baseline);
            let n = expected.1.admission_layout().unwrap().size();
            if n > 0 {
                let held = pool
                    .try_reserve_bytes(pool.limit_bytes() - baseline - n + 1)
                    .unwrap();
                assert!(matches!(
                    decode_usage(&bytes, &pool, Some(&mut controls)),
                    Err(Refusal::Decode(PreparedDecodeError::Destination(
                        LeafError::Allocation(ChargedBufferError::Admission(_))
                    )))
                ));
                drop(held);
                let held = pool
                    .try_reserve_bytes(pool.limit_bytes() - baseline - n)
                    .unwrap();
                assert_eq!(
                    decode_usage(&bytes, &pool, Some(&mut controls)).unwrap(),
                    expected
                );
                drop(held);
            }
            assert_eq!(pool.reserved_bytes(), baseline);
        }
    }

    #[test]
    fn sccp_retail_usage_read_and_write_preparation_defer_without_spending_on_refusal() {
        let _pin = crossbeam_epoch::pin();
        let (mut world, policy, _) = snapshot_fixture();
        let key = RetailDailyUsageKeyV1 {
            asset_definition_id: policy.asset_definition_id,
            physical_dataspace: policy.physical_dataspace,
            identity: iroha_data_model::asset::RetailIdentityCommitmentV1 { digest: [8; 32] },
            utc_day_start_ms: DAY_MS,
        };
        let amount: Quantity = "12345678901234567890123456789012345678901234567890"
            .parse()
            .unwrap();
        let inline = QuantityAccumulator::from_quantity(&amount);
        let bytes = norito::encode_canonical(&(key.clone(), amount)).unwrap();
        let path = usage_key(&key);
        world
            .smart_contract_state
            .insert(path.clone(), bytes.clone());
        let state = State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(header(2));
        let pool = block
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        block.world.policy_decode_controls =
            Some(crate::execution_attempt::PolicyDecodeControls::try_new(&pool).unwrap());
        for write in [false, true] {
            for physical in [false, true] {
                let tx = block.transaction();
                let check = || {
                    if write {
                        AdmittedUsage::prepare(tx.world(), key.clone(), inline).map(drop)
                    } else {
                        usage_for_exact_in_transaction(tx.world(), &key).map(drop)
                    }
                };
                check().unwrap();
                let baseline = pool.reserved_bytes();
                let layout = inline.admission_layout().unwrap();
                if physical {
                    let (result, refused) =
                        crate::test_allocations::refuse_one_layout_during(layout, check);
                    assert!(refused && result.is_err());
                    assert!(
                        tx.borrow_execution_deferral()
                            .unwrap()
                            .allocator_refusal()
                            .is_some()
                    );
                } else {
                    let held = pool
                        .try_reserve_bytes(pool.limit_bytes() - baseline)
                        .unwrap();
                    assert!(check().is_err());
                    let cause = tx.borrow_execution_deferral().unwrap();
                    assert!(
                        matches!(cause.allocation_refusal(), Some(iroha_allocation::AllocationRefusal::Capacity {release,requested_bytes,..})
                        if pool.is_source_of(release) && *requested_bytes == layout.size())
                    );
                    drop(held);
                }
                assert_eq!(pool.reserved_bytes(), baseline);
                assert!(tx.is_execution_deferred());
                assert_eq!(tx.world.smart_contract_state.get(&path), Some(&bytes));
            }
        }
        let mut tx = block.transaction();
        assert_eq!(
            usage_for_exact_in_transaction(tx.world(), &key).unwrap(),
            Some(inline)
        );
        let prepared = AdmittedUsage::prepare(tx.world(), key.clone(), inline).unwrap();
        assert_eq!(prepared.key(), &key);
        assert!(prepared._charge.belongs_to(&pool));
        assert_eq!(
            prepared._charge.layout(),
            inline.admission_layout().unwrap()
        );
        assert_eq!(prepared.encode().unwrap(), bytes);
        assert_eq!(
            prepared,
            AdmittedUsage::prepare(tx.world(), key.clone(), inline).unwrap()
        );
        let invalid =
            AdmittedUsage::prepare(tx.world(), key.clone(), QuantityAccumulator::zero()).unwrap();
        assert!(put_usage(&mut tx.world, &invalid).is_err());
        assert_eq!(tx.world.smart_contract_state.get(&path), Some(&bytes));
        let mut wrong = key.clone();
        wrong.utc_day_start_ms += DAY_MS;
        tx.world.smart_contract_state.insert(
            path.clone(),
            norito::encode_canonical(&(wrong, Quantity::one())).unwrap(),
        );
        assert!(usage_for_exact_in_transaction(tx.world(), &key).is_err());
        assert!(!tx.is_execution_deferred());
        put_usage(&mut tx.world, &prepared).unwrap();
        assert_eq!(tx.world.smart_contract_state.get(&path), Some(&bytes));
    }

    #[test]
    fn sccp_retail_original_charges_follow_the_cap_and_key_and_release_on_late_rejection() {
        let (_, mut policy, _) = snapshot_fixture();
        let bytes = norito::encode_canonical(&policy).unwrap();
        assert_eq!(policy_digest(&policy).unwrap(), *Hash::new(&bytes).as_ref());
        let pool = AllocationBudget::new(1 << 20);
        let other = AllocationBudget::new(pool.limit_bytes());
        let mut reservation = pool
            .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
            .unwrap();
        let mut controls =
            PreparedDecodeWorkspace::from_reservation(&pool, &mut reservation).unwrap();
        let baseline = pool.reserved_bytes();
        assert!(matches!(
            decode(&bytes, &other, Some(&mut controls)),
            Err(Refusal::Decode(PreparedDecodeError::Scope(
                PreparedDecodeScopeError::ForeignPool
            )))
        ));
        assert!(matches!(
            decode(&bytes[..4], &other, Some(&mut controls)),
            Err(Refusal::Decode(PreparedDecodeError::Codec(_)))
        ));
        assert_eq!(other.reserved_bytes(), 0);
        for borrowed in [true, false] {
            let row = decode(&bytes, &pool, borrowed.then_some(&mut controls)).unwrap();
            assert_eq!(&*row, &policy);
            assert_eq!(norito::encode_canonical(&*row).unwrap(), bytes);
            assert!(row._charges.iter().all(|charge| charge.belongs_to(&pool)));
            assert_eq!(
                row._charges[1].layout(),
                policy
                    .identity_issuer_public_key
                    .retained_allocation_layout()
            );
            let retained: usize = row
                ._charges
                .iter()
                .map(|charge| charge.layout().size())
                .sum();
            assert_eq!(pool.reserved_bytes(), baseline + retained);
            assert_eq!(row, decode(&bytes, &pool, None).unwrap());
            drop(row);
            assert_eq!(pool.reserved_bytes(), baseline);
        }
        policy.institutional_exceptions.insert(RetailInstitutionalExceptionV1 {
            source_account: policy.reserve_account.clone(),
            purpose: iroha_data_model::asset::retail_daily_limit::RetailMovementPurposeV1::ProtocolCustody,
        });
        let rejected = norito::encode_canonical(&policy).unwrap();
        assert!(matches!(
            decode(&rejected, &pool, Some(&mut controls)),
            Err(Refusal::Decode(PreparedDecodeError::Codec(_)))
        ));
        assert_eq!(pool.reserved_bytes(), baseline);
        assert!(decode(&bytes, &pool, Some(&mut controls)).is_ok());
        assert_eq!(pool.reserved_bytes(), baseline);
    }

    #[test]
    fn sccp_policy_dropped_during_another_job_funds_only_its_original_retry() {
        let (_, policy, _) = snapshot_fixture();
        let bytes = norito::encode_canonical(&policy).unwrap();
        let pool = AllocationBudget::new(1 << 20);
        let mut reservation = pool
            .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
            .unwrap();
        let mut controls =
            PreparedDecodeWorkspace::from_reservation(&pool, &mut reservation).unwrap();
        let baseline = pool.reserved_bytes();
        let (row, original) = pool
            .try_with_attempt_credits(None, || decode(&bytes, &pool, Some(&mut controls)).unwrap())
            .unwrap();
        let leaves = row
            ._charges
            .iter()
            .map(|charge| charge.layout().size())
            .sum::<usize>();
        assert!(leaves > 0);
        let previous = original.retained_bytes();
        let ((), foreign) = std::thread::scope(|threads| {
            threads
                .spawn(|| pool.try_with_attempt_credits(None, || drop(row)).unwrap())
                .join()
                .unwrap()
        });
        assert_eq!(original.retained_bytes(), previous + leaves);
        assert_eq!(foreign.retained_bytes(), 0);
        // No free pool capacity remains. The foreign job cannot use this graph's
        // refund, but its original job can reconstruct the exact same policy.
        let held = pool
            .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
            .unwrap();
        let ((), foreign) = pool
            .try_with_attempt_credits(Some(foreign), || {
                assert!(pool.try_reserve_bytes(1).is_err());
            })
            .unwrap();
        let ((), original) = pool
            .try_with_attempt_credits(Some(original), || {
                let retry = decode(&bytes, &pool, Some(&mut controls)).unwrap();
                assert_eq!(&*retry, &policy);
            })
            .unwrap();
        assert_eq!(original.retained_bytes(), previous + leaves);
        assert_eq!(foreign.retained_bytes(), 0);
        drop((held, foreign, original));
        assert_eq!(pool.reserved_bytes(), baseline);
        drop((controls, reservation));
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn sccp_retail_activation_read_defers_original_cap_and_key_pressure_and_can_retry() {
        let _pin = crossbeam_epoch::pin();
        let (mut world, policy, _) = snapshot_fixture();
        let id = &policy.asset_definition_id;
        let activation = activation_for_policy(&policy, 1_000).unwrap();
        world.smart_contract_state.insert(
            policy_key(id, policy.physical_dataspace),
            norito::encode_canonical(&policy).unwrap(),
        );
        world.smart_contract_state.insert(
            activation_key(id),
            norito::encode_canonical(&activation).unwrap(),
        );
        let state = State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(header(2));
        let pool = block
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        block.world.policy_decode_controls =
            Some(crate::execution_attempt::PolicyDecodeControls::try_new(&pool).unwrap());
        for physical in [false, true] {
            let tx = block.transaction();
            let read = || has_policy_for_definition_in_transaction(tx.world(), id);
            assert!(read().unwrap());
            let baseline = pool.reserved_bytes();
            if physical {
                let (result, refused) = crate::test_allocations::refuse_one_layout_during(
                    policy
                        .identity_issuer_public_key
                        .retained_allocation_layout(),
                    read,
                );
                assert!(refused && result.is_err());
                let reason = tx.borrow_execution_deferral().unwrap();
                assert!(reason.allocator_refusal().is_some());
                assert!(reason.allocation_refusal().is_none());
            } else {
                let held = pool
                    .try_reserve_bytes(pool.limit_bytes() - baseline)
                    .unwrap();
                assert!(read().is_err());
                let reason = tx.borrow_execution_deferral().unwrap();
                let Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) =
                    reason.allocation_refusal()
                else {
                    panic!("original pool capacity refusal expected");
                };
                assert!(pool.is_source_of(release));
                assert!(reason.allocator_refusal().is_none());
                drop(held);
            }
            assert_eq!(pool.reserved_bytes(), baseline);
            assert!(tx.is_execution_deferred());
            drop(tx);
            let retry = block.transaction();
            assert!(has_policy_for_definition_in_transaction(retry.world(), id).unwrap());
            assert!(!retry.is_execution_deferred());
        }
    }

    #[test]
    fn sccp_retail_missing_activation_and_policy_lookup_allocate_no_key() {
        let (world, policy, _) = snapshot_fixture();
        let state = State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(header(2));
        let tx = block.transaction();
        let id = &policy.asset_definition_id;
        let allocations = crate::test_allocations::allocations_during(|| {
            assert!(!has_policy_for_definition_in_transaction(tx.world(), id).unwrap());
            assert!(
                policy_for_exact_in_transaction(tx.world(), id, policy.physical_dataspace)
                    .unwrap()
                    .is_none()
            );
        });
        assert_eq!(allocations, 0);
    }
}
