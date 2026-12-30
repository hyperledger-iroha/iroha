//! Keep the issuer's domain and signature in their original pool through verification.

use super::*;
use iroha_allocation::ChargedBuffer;
use iroha_crypto::{ChargedSignature, SignatureOf};
use iroha_data_model::asset::{
    RetailIdentityAttestationBodyV1 as Body, RetailIdentityCommitmentV1,
};
use norito::core::DecodeRecordFields;

/// Move-only exact row. Its backing is destroyed before either charge returns.
#[derive(Debug)]
pub(crate) struct AdmittedIdentity {
    value: RetailIdentityAttestationV1,
    _charges: [AllocationCharge; 2],
}

impl std::ops::Deref for AdmittedIdentity {
    type Target = RetailIdentityAttestationV1;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

struct Identity<'a> {
    pool: &'a AllocationBudget,
    body: Option<(Body, AllocationCharge)>,
    row: Option<AdmittedIdentity>,
    valid: bool,
}

impl FieldDestination for Identity<'_> {
    type Error = LeafError;
}

impl PreparedRecordDestination<RetailIdentityAttestationV1> for Identity<'_> {
    fn reset(&mut self) {
        self.valid = false;
    }
}

impl SerializePayload for Identity<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), norito::Error> {
        self.row
            .as_ref()
            .filter(|_| self.valid)
            .ok_or(norito::Error::LengthMismatch)?
            .value
            .serialize(writer)
    }
}

impl DecodeField<0, String> for Identity<'_> {
    type Value = ChargedBuffer<u8>;
    fn decode_field(&mut self, field: CanonicalField<'_, String>) -> Result<Self::Value, Leaf> {
        field.with_payload(|bytes| {
            let (domain, used) = norito::core::borrow_canonical_string(bytes)?;
            if used != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            let mut buffer = ChargedBuffer::new(domain.len(), self.pool)
                .map_err(|error| Leaf::Destination(error.into()))?;
            buffer
                .append(domain.as_bytes())
                .expect("exact domain length");
            Ok(buffer)
        })
    }
}

macro_rules! inline_identity {
    ($index:literal, $ty:ty) => {
        impl DecodeField<$index, $ty> for Identity<'_> {
            type Value = $ty;
            fn decode_field(
                &mut self,
                field: CanonicalField<'_, $ty>,
            ) -> Result<Self::Value, Leaf> {
                Ok(field.decode_owned()?)
            }
        }
    };
}
inline_identity!(1, AssetDefinitionId);
inline_identity!(2, DataSpaceId);
inline_identity!(3, u64);
inline_identity!(4, AccountId);
inline_identity!(5, RetailIdentityCommitmentV1);
inline_identity!(6, [u8; 32]);

impl DecodeField<0, Body> for Identity<'_> {
    type Value = ();
    #[allow(unsafe_code)]
    fn decode_field(&mut self, field: CanonicalField<'_, Body>) -> Result<(), Leaf> {
        field.with_payload(|bytes| {
            let (
                (
                    domain,
                    asset_definition_id,
                    physical_dataspace,
                    policy_revision,
                    account_id,
                    identity,
                    uniqueness_evidence_digest,
                ),
                used,
            ) = Body::decode_fields(bytes, self)?;
            if used != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            // SAFETY: the sole field decoder copied validated UTF-8 into this exact
            // allocation. The immutable body precedes its charge both in this tuple
            // and in the final row. No fallible step separates either transfer.
            let (bytes, charge) = unsafe { domain.into_allocation_parts() };
            let domain = unsafe { String::from_utf8_unchecked(bytes) };
            self.body = Some((
                Body {
                    domain,
                    asset_definition_id,
                    physical_dataspace,
                    policy_revision,
                    account_id,
                    identity,
                    uniqueness_evidence_digest,
                },
                charge,
            ));
            Ok(())
        })
    }
}

impl DecodeField<1, SignatureOf<Body>> for Identity<'_> {
    type Value = ();
    #[allow(unsafe_code)]
    fn decode_field(&mut self, field: CanonicalField<'_, SignatureOf<Body>>) -> Result<(), Leaf> {
        let signature = field.with_payload(|bytes| {
            ChargedSignature::try_decode_payload(bytes, self.pool).map_err(|error| match error {
                DecodeIntoError::Codec(error) => Leaf::Codec(error),
                DecodeIntoError::Destination(error) => Leaf::Destination(error.into()),
            })
        })?;
        let (body, domain_charge) = self
            .body
            .take()
            .ok_or(Leaf::Destination(LeafError::Incomplete))?;
        // SAFETY: type binding moves the same signature bytes without cloning or
        // resizing. This immutable row drops both leaves before either charge.
        let (signature, signature_charge) = unsafe { signature.into_allocation_parts() };
        self.row = Some(AdmittedIdentity {
            value: RetailIdentityAttestationV1 {
                body,
                signature: SignatureOf::from_signature(signature),
            },
            _charges: [domain_charge, signature_charge],
        });
        self.valid = true;
        Ok(())
    }
}

fn decode_identity(
    bytes: &[u8],
    pool: &AllocationBudget,
    workspace: Option<&mut PreparedDecodeWorkspace>,
) -> Result<AdmittedIdentity, Refusal> {
    let mut destination = Identity {
        pool,
        body: None,
        row: None,
        valid: false,
    };
    decode_record::<RetailIdentityAttestationV1, _>(bytes, pool, workspace, &mut destination)?;
    destination
        .row
        .ok_or(Refusal::Decode(PreparedDecodeError::Destination(
            LeafError::Incomplete,
        )))
}

pub(crate) fn read_identity(
    owner: &WorldTransaction<'_, '_>,
    bytes: &[u8],
) -> Result<AdmittedIdentity, InstructionExecutionError> {
    read_with(owner, bytes, "identity attestation", decode_identity)
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::snapshot_fixture;
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::header;
    use iroha_data_model::asset::RETAIL_IDENTITY_ATTESTATION_DOMAIN_V1;

    fn attestation(
        policy: &RetailDailyLimitPolicyV1,
        issuer: &iroha_crypto::KeyPair,
    ) -> RetailIdentityAttestationV1 {
        let body = Body {
            domain: RETAIL_IDENTITY_ATTESTATION_DOMAIN_V1.to_owned(),
            asset_definition_id: policy.asset_definition_id.clone(),
            physical_dataspace: policy.physical_dataspace,
            policy_revision: policy.revision,
            account_id: policy.identity_issuer.clone(),
            identity: RetailIdentityCommitmentV1 { digest: [8; 32] },
            uniqueness_evidence_digest: [9; 32],
        };
        RetailIdentityAttestationV1 {
            signature: SignatureOf::try_new(issuer.private_key(), &body).unwrap(),
            body,
        }
    }

    #[test]
    fn sccp_identity_retains_exact_original_leaves_and_canonical_work() {
        let (_, policy, issuer) = snapshot_fixture();
        let mut identity = attestation(&policy, &issuer);
        let bytes = norito::encode_canonical(&identity).unwrap();
        let limits = norito::canonical_decode_limits(bytes.len());
        let pool = AllocationBudget::new(1 << 20);
        let mut reservation = pool
            .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
            .unwrap();
        let mut controls =
            PreparedDecodeWorkspace::from_reservation(&pool, &mut reservation).unwrap();
        let baseline = pool.reserved_bytes();
        let (ordinary, nominal) = norito::core::with_decode_limits_measured(limits, || {
            controls.decode_canonical::<RetailIdentityAttestationV1>(&bytes, limits)
        });
        assert_eq!(ordinary.unwrap(), identity);
        let (actual, work) = norito::core::with_decode_limits_measured(limits, || {
            decode_identity(&bytes, &pool, Some(&mut controls))
        });
        assert_eq!(work, nominal);
        let row = actual.unwrap();
        assert_eq!(*row, identity);
        assert_eq!(
            row.verify_for(&policy, &policy.identity_issuer),
            Ok(identity.body.identity)
        );
        assert_eq!(norito::encode_canonical(&*row).unwrap(), bytes);
        assert!(row._charges.iter().all(|charge| charge.belongs_to(&pool)));
        assert_eq!(row._charges[0].layout().size(), identity.body.domain.len());
        assert_eq!(
            row._charges[1].layout(),
            identity.signature.retained_allocation_layout()
        );
        let retained = identity.body.domain.len() + identity.signature.payload().len();
        assert_eq!(pool.reserved_bytes(), baseline + retained);
        drop(row);
        assert_eq!(pool.reserved_bytes(), baseline);
        assert_eq!(*decode_identity(&bytes, &pool, None).unwrap(), identity);
        identity.signature =
            SignatureOf::from_signature(iroha_crypto::Signature::from_bytes(&[0; 64]));
        let invalid = norito::encode_canonical(&identity).unwrap();
        assert!(matches!(
            decode_identity(&invalid, &pool, Some(&mut controls)),
            Err(Refusal::Decode(PreparedDecodeError::Codec(_)))
        ));
        assert_eq!(pool.reserved_bytes(), baseline);
    }

    #[test]
    fn sccp_identity_late_cross_thread_refund_only_funds_the_owning_retry() {
        let (_, policy, issuer) = snapshot_fixture();
        let identity = attestation(&policy, &issuer);
        let bytes = norito::encode_canonical(&identity).unwrap();
        let leaves = identity.body.domain.len() + identity.signature.payload().len();
        let pool = AllocationBudget::new(1 << 20);
        let mut reservation = pool
            .try_reserve_layouts(PreparedDecodeWorkspace::allocation_layouts())
            .unwrap();
        let mut controls =
            PreparedDecodeWorkspace::from_reservation(&pool, &mut reservation).unwrap();
        let baseline = pool.reserved_bytes();
        let held = pool
            .try_reserve_bytes(
                pool.limit_bytes()
                    - baseline
                    - iroha_allocation::RetainedAttemptCredits::allocation_layout().size()
                    - leaves,
            )
            .unwrap();
        let (row, credits) = pool
            .try_with_attempt_credits(None, || {
                let row = decode_identity(&bytes, &pool, Some(&mut controls)).unwrap();
                assert!(pool.try_reserve_bytes(1).is_err());
                row
            })
            .unwrap();
        assert_eq!(credits.retained_bytes(), 0);
        std::thread::spawn(move || drop(row)).join().unwrap();
        assert_eq!(credits.retained_bytes(), leaves);
        assert!(pool.try_reserve_bytes(1).is_err());
        let (retry, credits) = pool
            .try_with_attempt_credits(Some(credits), || {
                decode_identity(&bytes, &pool, Some(&mut controls)).unwrap()
            })
            .unwrap();
        assert_eq!(*retry, identity);
        assert_eq!(credits.retained_bytes(), 0);
        drop(credits);
        // Cancellation retires the attempt, but its control lives through the last leaf.
        assert!(pool.try_reserve_bytes(1).is_err());
        std::thread::spawn(move || drop(retry)).join().unwrap();
        drop(held);
        assert_eq!(pool.reserved_bytes(), baseline);
    }

    #[test]
    fn sccp_identity_deferred_leaves_release_to_their_source_and_recheck_current_state() {
        let _pin = crossbeam_epoch::pin();
        let (mut world, policy, issuer) = snapshot_fixture();
        let identity = attestation(&policy, &issuer);
        let bytes = norito::encode_canonical(&identity).unwrap();
        let path = identity_key(
            &policy.asset_definition_id,
            policy.physical_dataspace,
            &policy.identity_issuer,
        );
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
        let read = |owner: &WorldTransaction<'_, '_>| {
            identity_for_exact_in_transaction(
                owner,
                &policy.asset_definition_id,
                policy.physical_dataspace,
                &policy.identity_issuer,
            )
        };
        for (available, size) in [
            (0, identity.body.domain.len()),
            (
                identity.body.domain.len(),
                identity.signature.payload().len(),
            ),
        ] {
            for physical in [false, true] {
                let tx = block.transaction();
                assert_eq!(*read(tx.world()).unwrap().unwrap(), identity);
                let baseline = pool.reserved_bytes();
                if physical {
                    let (result, refused) = crate::test_allocations::refuse_one_layout_during(
                        std::alloc::Layout::array::<u8>(size).unwrap(),
                        || read(tx.world()),
                    );
                    assert!(refused && result.is_err());
                    assert!(
                        tx.borrow_execution_deferral()
                            .unwrap()
                            .allocator_refusal()
                            .is_some()
                    );
                } else {
                    let held = pool
                        .try_reserve_bytes(pool.limit_bytes() - baseline - available)
                        .unwrap();
                    assert!(read(tx.world()).is_err());
                    assert!(matches!(
                        tx.borrow_execution_deferral().unwrap().allocation_refusal(),
                        Some(iroha_allocation::AllocationRefusal::Capacity { release, requested_bytes, .. })
                            if pool.is_source_of(release) && *requested_bytes == size
                    ));
                    drop(held);
                }
                assert!(tx.is_execution_deferred());
                assert_eq!(tx.world.smart_contract_state.get(&path), Some(&bytes));
                assert_eq!(pool.reserved_bytes(), baseline);
            }
        }
        let mut tx = block.transaction();
        assert_eq!(*read(tx.world()).unwrap().unwrap(), identity);
        let mut other = identity;
        other.body.account_id = policy.reserve_account.clone();
        tx.world
            .smart_contract_state
            .insert(path, norito::encode_canonical(&other).unwrap());
        assert!(read(tx.world()).is_err());
        assert!(!tx.is_execution_deferred());
    }
}
