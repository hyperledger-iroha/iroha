//! A retained parent verdict answers only for the receipts and the authority that proved it.

use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::block::CommitCertificate;
use iroha_sumeragi::{availability::AvailabilityFrame, types::SIGNATURE_LEN};

fn chain() -> CertifiedTestChain {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit_at(2_000, Vec::new());
    chain.commit_at(3_000, Vec::new());
    chain
}

fn prepare(view: &impl StateReadOnly) -> ParentServicePreparation {
    let mut prepared = ParentServicePreparation::default();
    prepared.prepare(view, 3).unwrap();
    prepared
}

#[test]
fn one_attempt_proves_its_parent_once_and_rechecks_every_lend() {
    let _epoch = crossbeam_epoch::pin();
    let chain = chain();
    let view = chain.state().view();
    let mut prepared = prepare(&view);
    let parent = prepared.native_current().unwrap().block().clone();
    let workers = || chain.state().pipeline_parallelism().pool();

    let (copied, proving) =
        relation_counts::measure(|| prepared.prepare_producer_copy(&view, &parent, workers()));
    copied.unwrap();
    assert_eq!(proving.qcs, [3], "the first pass is the whole native check");
    let (lent, lending) =
        relation_counts::measure(|| prepared.proposal_original(&view, &parent).unwrap());
    assert!(lending.qcs.is_empty(), "the lend repeats no signature");
    assert_eq!(
        lent.as_slice(),
        parent.commit_certificate().unwrap().commit_qc()
    );
    let (again, retry) =
        relation_counts::measure(|| prepared.prepare_producer_copy(&view, &parent, workers()));
    again.unwrap();
    assert!(retry.qcs.is_empty(), "a retry keeps the first verdict");

    // The assembly parent is no part of the verdict.
    let foreign = chain.committed(2);
    assert!(matches!(
        prepared.check_producer_relation(foreign.block()),
        Err(ParentServiceError::Invalid(_))
    ));
    // A caller with its own codec allowance pays for its own check, as before.
    let (charged, counted) =
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 26), || {
            relation_counts::measure(|| prepared.proposal_original(&view, &parent))
        });
    charged.unwrap();
    assert_eq!(counted.qcs, [3]);
}

#[test]
fn a_parent_verdict_answers_for_no_other_frame_authority_instance_or_scope() {
    let _epoch = crossbeam_epoch::pin();
    let chain = chain();
    let view = chain.state().view();
    let mut proved = prepare(&view);
    let parent = proved.native_current().unwrap().block().clone();
    proved.prepare_producer_copy(&view, &parent, None).unwrap();

    // The same block hash and the same quorum certificate with one changed row signature.
    let certificate = parent.commit_certificate().unwrap();
    let table: AvailabilityFrame = norito::decode_canonical(certificate.availability()).unwrap();
    let mut rows = table.as_slice().to_vec();
    let last = rows.len() - SIGNATURE_LEN;
    rows[last] ^= 1;
    let height = NonZeroUsize::new(3).unwrap();
    chain.kura().replace_native_certificate_for_test(
        height,
        CommitCertificate::from_untrusted_parts(
            certificate.consensus_header().to_vec(),
            certificate.commit_qc().to_vec(),
            certificate.result_preimage().to_vec(),
            norito::encode_canonical(&AvailabilityFrame::from_untrusted(rows).unwrap()).unwrap(),
        ),
    );
    let mut damaged = prepare(&view);
    chain
        .kura()
        .replace_native_certificate_for_test(height, certificate.clone());
    let own = damaged.authority.take();
    damaged.authority = proved.authority.take();
    let carried = damaged.check_producer_relation(&parent);
    assert!(
        carried.is_err(),
        "a parent verdict must not answer for another frame of the same block"
    );
    damaged.authority = own;
    let refused = damaged.check_producer_relation(&parent).unwrap_err();
    assert_eq!(carried.unwrap_err().to_string(), refused.to_string());
    assert!(
        refused
            .to_string()
            .contains("signed availability: Signature"),
        "{refused}"
    );
    damaged.prove_native_relation().unwrap_err();
    assert!(
        damaged.check_producer_relation(&parent).is_err(),
        "a refused check leaves no verdict"
    );

    // Another authority for the same receipts has proved nothing.
    let mut prepared = prepare(&view);
    let parent = prepared.native_current().unwrap().block().clone();
    prepared.prove_native_relation().unwrap();
    let count = |prepared: &ParentServicePreparation| {
        let (result, counts) =
            relation_counts::measure(|| prepared.check_producer_relation(&parent));
        (result.is_ok(), counts.qcs)
    };
    assert_eq!(count(&prepared), (true, Vec::new()));
    let fresh = executed_successor_authority(
        prepared.predecessor.as_ref().unwrap().frame.committed(),
        prepared.native_current().unwrap(),
        &view.execution_budget(),
    )
    .unwrap()
    .into_graph();
    let original = prepared.authority.replace(fresh.into());
    assert_eq!(count(&prepared), (true, vec![3]));
    prepared.authority = original;
    assert_eq!(count(&prepared), (true, Vec::new()));

    // The verdict names its instance and its root scope.
    let identity = prepared.authenticated.unwrap();
    prepared.authenticated.as_mut().unwrap().0.0[0] ^= 1;
    assert!(!count(&prepared).0);
    prepared.authenticated = Some((
        identity.0,
        SumeragiRootScope::Dataspace {
            parent_network_id: *view.network_id(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(7),
        },
    ));
    assert_ne!(count(&prepared), (true, Vec::new()));
    prepared.authenticated = Some(identity);
    assert_eq!(count(&prepared), (true, Vec::new()));
}
