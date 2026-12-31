//! Genuine signed-genesis intent controls; no current admission is inferred at H1.
use super::*;
use crate::{
    query::provider_admission as native,
    smartcontracts::isi::sorafs_provider_admission::test_fixture::{
        NOW, ProviderAdmissionTestFixtureV1 as Fixture, key,
    },
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::sorafs::provider_admission::governance::{
    InitialProviderAdmissionCouncilV1, InitialProviderAdmissionV1,
};
use std::cell::Cell;

fn chain() -> (CertifiedTestChain, InitializeSorafsProviderAdmissionV1) {
    chain_with_world(World::new())
}

fn chain_with_world(world: World) -> (CertifiedTestChain, InitializeSorafsProviderAdmissionV1) {
    let fixture = Fixture::new();
    let initialize = InitializeSorafsProviderAdmissionV1 {
        council: InitialProviderAdmissionCouncilV1 {
            policy_id: fixture.policy.policy_id,
            trusted_signers: fixture.policy.trusted_signers.clone(),
            signature_threshold: 1,
        },
        providers: vec![InitialProviderAdmissionV1 {
            owner: AccountId::new(key(1).public_key().clone()),
            material: norito::encode_canonical(&ProviderAdmissionGenesisMaterialV1 {
                proposal: fixture.envelope.proposal.clone(),
                advert_body: fixture.envelope.advert_body.clone(),
                issued_at: NOW,
                retention_epoch: NOW + 3600,
            })
            .unwrap(),
        }],
    };
    let mut config = TestChainConfig::new(world, NOW * 1000);
    config.genesis_key = key(1);
    config.genesis_instructions = vec![initialize.clone().into()];
    (CertifiedTestChain::start(config).unwrap(), initialize)
}

#[test]
fn adopted_checkpoint_provider_originals_refuse_before_any_genesis_read() {
    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let (mut chain, _) = chain_with_world(world);
    chain.commit_at(NOW * 1000 + 1, Vec::new());
    let certificate = crate::state::native_execution_tip::adoption_fixture::certificate(&chain);
    let pin = certificate.record.id().unwrap();
    let approval = certificate.verify(chain.network_id(), &pin).unwrap();
    chain.kura().install_verified_adoption(approval).unwrap();
    let view = chain.state().view();
    let budget = AllocationBudget::new(0);
    let called = Cell::new(false);
    let read = classify_genesis_provider_admission_originals_v1(&view, 3, &budget, |_| {
        called.set(true);
        Ok(())
    });
    assert_eq!(
        read,
        Err(GenesisProviderOriginalsReadErrorV1::Admission(
            ProviderAdmissionErrorV1::Rejected
        ))
    );
    assert!(!called.get());
    assert!(matches!(
        native::certify_current_block(&view),
        Err(ProviderAdmissionErrorV1::Rejected)
    ));
    native::ORIGINAL_GENESIS_READS.with(|count| count.set(0));
    for start in [
        native::AdmissionHistoryStart::Tip,
        native::AdmissionHistoryStart::VerifiedCheckpoint,
    ] {
        let mut reader = native::GenesisRead::at_start(&view, start);
        assert_eq!(
            native::authenticate_current_head(&mut reader),
            Err(ProviderAdmissionErrorV1::Rejected)
        );
    }
    native::ORIGINAL_GENESIS_READS.with(|count| assert_eq!(count.get(), 0));
}

#[test]
fn original_signed_intent_is_available_at_h1_without_current_execution_authority() {
    let (mut chain, initialize) = chain();
    let budget = AllocationBudget::new(2 * 1024 * 1024 * 1024);
    let expected: ProviderAdmissionGenesisMaterialV1 =
        native::decode_frame(&initialize.providers[0].material).unwrap();
    let provider =
        iroha_data_model::sorafs::capacity::ProviderId::new(expected.proposal.provider_id);
    assert!(
        native::read_finalized_provider_admission_v1(&chain.state().view(), provider, NOW).is_err()
    );
    for height in [1, 2] {
        if height == 2 {
            chain.commit_at(NOW * 1000 + 1, Vec::new());
        }
        let called = Cell::new(false);
        with_genesis_provider_admission_originals_v1(
            &chain.state().view(),
            3,
            &budget,
            |originals| {
                called.set(true);
                assert_eq!(originals.len(), 1);
                assert_eq!(originals[0].0, initialize.providers[0].owner);
                assert_eq!(originals[0].1, expected);
                assert!(budget.reserved_bytes() > 0);
                Ok(())
            },
        )
        .unwrap();
        assert!(called.get());
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
#[test]
fn original_intent_bounds_and_pool_refusal_never_enter_the_callback() {
    let (chain, _) = chain();
    let called = Cell::new(false);
    let read = |view: &crate::state::StateView<'_>, maximum, bytes| {
        with_genesis_provider_admission_originals_v1(
            view,
            maximum,
            &AllocationBudget::new(bytes),
            |_| {
                called.set(true);
                Ok(())
            },
        )
    };
    let capacity = 2 * 1024 * 1024 * 1024;
    let view = chain.state().view();
    for maximum in [0, PROVIDER_ADMISSION_GENESIS_MAX_PROVIDERS_V1 + 1] {
        assert_eq!(
            read(&view, maximum, capacity),
            Err(ProviderAdmissionErrorV1::Rejected)
        );
    }
    assert_eq!(read(&view, 3, 0), Err(ProviderAdmissionErrorV1::Deferred));
    let absent = CertifiedTestChain::start(TestChainConfig::new(World::new(), NOW * 1000)).unwrap();
    assert_eq!(
        read(&absent.state().view(), 3, capacity),
        Err(ProviderAdmissionErrorV1::Rejected)
    );
    assert!(!called.get());
    assert_eq!(read(&view, 3, capacity), Ok(()));
    assert!(called.get());
}

#[test]
fn genesis_originals_report_only_one_matching_inflight_append() {
    use crate::sumeragi::test_chain::Signers;
    let (mut chain, _) = chain();
    let state = std::sync::Arc::clone(chain.state());
    let budget = AllocationBudget::new(2 * 1024 * 1024 * 1024);
    let proposal = chain.proposal(Some(NOW * 1000 + 1), Vec::new());
    let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
    pending.prepare(Signers::Quorum).unwrap();
    pending.append_prepared().unwrap();
    {
        let captured = state.view();
        assert_eq!(state.committed_height(), 1);
        for _ in 0..2 {
            let result =
                classify_genesis_provider_admission_originals_v1(&captured, 3, &budget, |_| {
                    panic!("stale State entered callback")
                });
            assert_eq!(
                result,
                Err::<(), _>(GenesisProviderOriginalsReadErrorV1::StateBehind(2))
            );
        }
        let rejected =
            || GenesisProviderOriginalsReadErrorV1::Admission(ProviderAdmissionErrorV1::Rejected);
        assert_eq!(original_frontier(&captured, 0, true), Err(rejected()));
        let metered = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(1 << 24, 1 << 24, 1 << 24, 1 << 25, 64),
            || original_frontier(&captured, 3, true),
        );
        assert_eq!(metered, Err(rejected()));
        assert!(
            with_genesis_provider_admission_originals_v1(
                &captured,
                3,
                &budget,
                |_| -> Result<(), _> { panic!("independent stale read entered callback") }
            )
            .is_err()
        );
    }
    pending.publish(Signers::Quorum).unwrap();
    assert_eq!(
        classify_genesis_provider_admission_originals_v1(
            &state.view(),
            3,
            &budget,
            |v| Ok(v.len())
        ),
        Ok(1)
    );
    assert_eq!(
        classify_genesis_provider_admission_originals_v1(
            &state.view(),
            3,
            &budget,
            |_| Err::<(), _>(ProviderAdmissionErrorV1::Rejected)
        ),
        Err(GenesisProviderOriginalsReadErrorV1::Admission(
            ProviderAdmissionErrorV1::Rejected
        ))
    );
}

#[test]
fn provider_genesis_signature_needs_local_encoding_before_a_verdict() {
    let (chain, _) = chain();
    let signed = chain.genesis().external_transactions().find(|tx| {
        matches!(tx.instructions(), Executable::Instructions(instructions)
            if instructions.iter().any(|instruction| instruction.as_any().is::<InitializeSorafsProviderAdmissionV1>()))
    }).unwrap();
    let allowance = norito::core::EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_operations: 0,
        max_depth: usize::MAX,
    };
    let mut observed = None;
    let _ = norito::core::with_bounded_encode_work(allowance, || {
        observed = Some(verify_genesis_signature(signed));
        Ok(())
    });
    assert_eq!(observed, Some(Err(ProviderAdmissionErrorV1::Deferred)));
    assert_eq!(verify_genesis_signature(signed), Ok(()));
    let mut changed = signed.clone();
    changed.set_signature(iroha_data_model::transaction::TransactionSignature(
        iroha_crypto::SignatureOf::try_new(key(2).private_key(), signed.payload()).unwrap(),
    ));
    assert_eq!(
        verify_genesis_signature(&changed),
        Err(ProviderAdmissionErrorV1::Rejected)
    );
}

#[test]
fn provider_admission_retains_only_local_decoder_and_writer_refusals() {
    use native::ProviderAdmissionErrorV1::{Deferred, Rejected};
    let fixture = Fixture::new();
    let frame = norito::encode_canonical(&fixture.policy).unwrap();
    let decode =
        |bytes: &[u8]| native::decode_frame::<native::ProviderAdmissionCouncilPolicyV1>(bytes);
    let tiny = norito::DecodeLimits::new(1 << 24, 1 << 24, 1 << 24, 0, 128);
    assert_eq!(
        norito::with_decode_limits_scope(tiny, || decode(&frame)),
        Err(Deferred)
    );
    assert_eq!(decode(&frame).unwrap(), fixture.policy);
    assert_eq!(decode(&frame[..frame.len() - 1]), Err(Rejected));
    assert_eq!(
        native::encoding_error(norito::Error::NonCanonicalEncoding),
        Rejected
    );
    assert_eq!(
        native::encoding_error(norito::Error::AllocationFailed { bytes: 9 }),
        Deferred
    );
    assert_eq!(
        native::envelope_error(native::ProviderAdmissionEnvelopeError::Serialization {
            context: sorafs_manifest::provider_admission::ProviderAdmissionSerializationContext::RetainedEnvelope,
            source: norito::Error::AllocationFailed { bytes: 9 },
        }),
        Deferred
    );
    assert_eq!(
        native::policy_error(native::ProviderAdmissionCouncilPolicyValidationErrorV1::Expired),
        Rejected
    );
    assert_eq!(
        native::policy_error(
            native::ProviderAdmissionCouncilPolicyValidationErrorV1::CanonicalEncoding
        ),
        Deferred
    );
    assert_eq!(
        Rejected.to_string(),
        "native provider admission unavailable"
    );
    assert_eq!(Deferred.to_string(), Rejected.to_string());
}
