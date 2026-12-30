//! Real signed genesis, the exact schedule, rollback and certified replay.

use super::*;
use crate::{
    runtime::{catalog::additions::PARLIAMENT_ANONYMOUS, taira_activation::queue_admits},
    state::{World, WorldBlock},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
};
use iroha_crypto::{KeyPair, Signature};
use iroha_data_model::{
    parameter::{Parameter, runtime_upgrade_policy::RuntimeUpgradePolicyV1},
    runtime::{
        child_admin::{ChildRootIdentityV1, ChildRuntimeAdminPolicyV1, ChildRuntimeAdminStateV1},
        lifecycle::{ChangeSetStatusV1, RuntimeNoticeV1},
        parliament_candidate_activation::{
            ParliamentCandidateActivationPlanV1, parliament_candidate_activation_grant_v1,
        },
    },
    transaction::SignedTransaction,
};
use iroha_model_base::topology::DataSpaceId;

const NOTICE: RuntimeNoticeV1 = RuntimeNoticeV1 {
    blocks: 2,
    ms: 1,
    approval_cushion_ms: 0,
};

fn start(granted: bool) -> (CertifiedTestChain, KeyPair) {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    let upgrade = RuntimeUpgradePolicyV1 {
        activation: NOTICE,
        disable: NOTICE,
        support_window_blocks: 3.try_into().unwrap(),
    };
    config.genesis_parameters.extend([
        Parameter::Custom(upgrade.to_custom_parameter().unwrap()),
        Parameter::Custom(
            ParliamentCandidateTestingPolicyV1::CANDIDATE_V1
                .to_custom_parameter()
                .unwrap(),
        ),
    ]);
    if granted {
        config
            .genesis_parameters
            .push(Parameter::Custom(parliament_candidate_activation_grant_v1()));
    }
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    let signer = prepared.clock.clone();
    (CertifiedTestChain::from_prepared(prepared).unwrap(), signer)
}

fn plan(chain: &CertifiedTestChain) -> ParliamentCandidateActivationPlanV1 {
    let view = chain.state().view();
    let network = chain.network_id();
    let change_set = crate::runtime::draft_addition(
        view.world(),
        network,
        PARLIAMENT_ANONYMOUS.module,
        8,
        *network.as_bytes(),
    )
    .unwrap();
    ParliamentCandidateActivationPlanV1 {
        chain_id: view.chain_id.clone(),
        network_id: network,
        change_set,
        committee: crate::runtime::attestation::support_committee(view.world(), 2)
            .unwrap()
            .try_into()
            .unwrap(),
        notice: NOTICE,
        expires_at_unix_ms: 2_000,
    }
}

fn certify(plan: ParliamentCandidateActivationPlanV1) -> ScheduleParliamentCandidateActivationV1 {
    let message = plan.signing_bytes().unwrap();
    let keys = fixture_keys();
    let signatures = std::array::from_fn(|i| {
        let key = keys
            .iter()
            .find(|key| key.public_key() == &plan.committee[i])
            .unwrap();
        Signature::new(key.private_key(), &message)
    });
    ScheduleParliamentCandidateActivationV1 {
        certificate: ParliamentCandidateActivationCertificateV1 { plan, signatures },
    }
}

fn signed(
    chain: &CertifiedTestChain,
    key: &KeyPair,
    plan: ParliamentCandidateActivationPlanV1,
    at: u64,
) -> SignedTransaction {
    chain.sign(key, [certify(plan).into()], at)
}

#[test]
fn fresh_candidate_schedule_keeps_normal_notice_support_and_replay() {
    let wire = ScheduleParliamentCandidateActivationV1::WIRE_ID;
    assert!(!crate::runtime::catalog::is_baseline_instruction(wire));
    let (mut chain, key) = start(true);
    let original = plan(&chain);
    let id = original.change_set.id().unwrap();
    let signed_plan = signed(&chain, &key, original.clone(), 1_001);
    assert!(queue_admits(&chain.state().view(), &signed_plan));
    assert_eq!(chain.commit(vec![signed_plan]), [true]);
    let retry = signed(&chain, &key, original.clone(), 1_002);
    assert!(!queue_admits(&chain.state().view(), &retry));
    let (mut replay, _) = start(true);
    replay.replay_from(&chain).unwrap();
    for source in [&chain, &replay] {
        let view = source.state().view();
        let record = view.world().runtime_change_sets().get(&id).unwrap();
        assert_eq!(record.change_set, original.change_set);
        assert_eq!(record.status, ChangeSetStatusV1::Scheduled);
        assert_eq!(record.support_window_blocks.get(), 3);
        assert_eq!(record.notice, NOTICE);
        assert!(record.attestations.is_empty());
        let bytes = view
            .world()
            .smart_contract_state()
            .get(&certificate_path())
            .unwrap();
        assert_eq!(
            ParliamentCandidateActivationCertificateV1::from_bytes(bytes)
                .unwrap()
                .plan,
            original
        );
        assert!(
            crate::runtime::taira_parliament_bootstrap::retained(view.world())
                .unwrap()
                .is_none()
        );
    }
    // No support. The grant cannot itself activate anything, even on replay.
    while chain.height() < 11 {
        chain.commit_at(1_002 + chain.height(), Vec::new());
    }
    let view = chain.state().view();
    assert!(matches!(
        view.world().runtime_change_sets().get(&id).unwrap().status,
        ChangeSetStatusV1::Lapsed(_)
    ));
    assert_eq!(
        view.world().runtime_selection(),
        &crate::runtime::release_catalog().unwrap().baseline
    );
}

#[test]
fn candidate_policy_alone_mixed_envelopes_and_altered_plans_are_unbound() {
    let (ungranted, key) = start(false);
    let unbound = signed(&ungranted, &key, plan(&ungranted), 1_001);
    assert!(!queue_admits(&ungranted.state().view(), &unbound));
    let (chain, key) = start(true);
    let original = plan(&chain);
    let single = certify(original.clone());
    let mixed = chain.sign(&key, [single.clone().into(), single.clone().into()], 1_001);
    assert!(!queue_admits(&chain.state().view(), &mixed));
    let mut missing = single.clone();
    missing.certificate.signatures[0] = missing.certificate.signatures[1].clone();
    let incomplete = chain.sign(&key, [missing.into()], 1_001);
    assert!(!queue_admits(&chain.state().view(), &incomplete));
    for case in 0..5 {
        let mut other = original.clone();
        match case {
            0 => other.chain_id = ChainId::from("another-candidate"),
            1 => other.committee.swap(0, 3),
            2 => other.expires_at_unix_ms = 999,
            3 => other.change_set.effective_height = 3,
            _ => other.change_set.successor.0[0] ^= 1,
        }
        let bad = signed(&chain, &key, other, 1_001);
        assert!(!queue_admits(&chain.state().view(), &bad));
    }
    let mut block = chain
        .state()
        .block(iroha_data_model::block::BlockHeader::new(
            2.try_into().unwrap(),
            None,
            None,
            1_001,
            0,
        ));
    let mut tx = block.transaction();
    assert!(single.execute(chain.genesis_account(), &mut tx).is_err());
}

#[test]
fn candidate_scope_and_policy_refusals_defer_and_retry_the_same_signed_plan() {
    let (chain, _) = start(true);
    let certificate = certify(plan(&chain)).certificate;
    let expected = certificate.plan.id().unwrap();
    let view = chain.state().view();
    let check = || {
        validate_context(
            &certificate,
            view.world(),
            &view.chain_id,
            chain.network_id(),
            2,
            1_001,
            &certificate.plan.committee,
        )
    };
    let limits = |bytes| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 64);
    // Charge the actual metadata reads. Cutting the last allocation used to
    // expose the second root read through the operator's diagnostic wrapper.
    let charged = norito::with_decode_limits_scope(limits(usize::MAX), || {
        assert_eq!(check().unwrap(), expected);
        usize::MAX
            - norito::core::active_decode_limits_remaining()
                .unwrap()
                .max_total_allocated_bytes()
    });
    assert!(charged > 0);
    for cap in [0, charged - 1] {
        let result = norito::with_decode_limits_scope(limits(cap), check);
        let Err(ExecutionAttemptError::Deferred(reason)) = result else {
            panic!("a local allocation refusal must defer candidate scheduling")
        };
        // The routing reader captures the decoder's scope. The policy's JSON
        // adapter reports the active limit directly. Both must be retryable.
        assert_eq!(
            reason.reason(),
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity
        );
        if cap == 0 {
            assert_eq!(
                reason.decode_refusal().expect("root metadata").kind(),
                norito::core::DecodeLocalRefusalKind::EnclosingLimit
            );
        }
    }
    assert_eq!(
        norito::with_decode_limits_scope(limits(charged), check).unwrap(),
        expected
    );
    assert!(view.world().runtime_change_sets().iter().next().is_none());
    assert!(
        view.world()
            .smart_contract_state()
            .get(&certificate_path())
            .is_none()
    );
}

/// Guards the child administrator condition in `validate_context`. The signed root scope stays
/// Global here, so only the presence of that state separates the refusal from the accepted plan.
#[test]
fn a_root_with_child_administrator_state_refuses_the_same_signed_plan() {
    let (chain, admin) = start(true);
    let certificate = certify(plan(&chain)).certificate;
    let expected = certificate.plan.id().unwrap();
    let mut world = chain.state().world.block();
    let check = |world: &WorldBlock<'_>| {
        validate_context(
            &certificate,
            world,
            &certificate.plan.chain_id,
            chain.network_id(),
            2,
            1_001,
            &certificate.plan.committee,
        )
    };
    assert_eq!(check(&world).unwrap(), expected);

    let child = ChildRuntimeAdminStateV1 {
        root: ChildRootIdentityV1 {
            network: chain.network_id(),
            parent_network: chain.network_id(),
            dataspace: DataSpaceId::new(7),
            instance: [0x37; 32],
        },
        policy: ChildRuntimeAdminPolicyV1 {
            revision: 1,
            admins: vec![admin.public_key().clone()],
            threshold: 1,
            notice: RuntimeUpgradePolicyV1 {
                activation: NOTICE,
                disable: NOTICE,
                support_window_blocks: 3.try_into().unwrap(),
            },
            provenance: None,
        },
        next_nonce: 0,
    };
    child.validate().unwrap();
    *world.runtime_child_admin_state.get_mut() = Some(child);
    let refusal = check(&world).unwrap_err();
    assert!(
        matches!(
            &refusal,
            ExecutionAttemptError::Rejected(ValidationFail::NotPermitted(reason))
                if reason == "Parliament candidate activation: requires the unqualified Global \
                              testing network and its four validators"
        ),
        "{refusal:?}"
    );

    *world.runtime_child_admin_state.get_mut() = None;
    assert_eq!(check(&world).unwrap(), expected);
}

#[test]
fn mismatched_committed_notice_rolls_back_without_consuming_the_grant() {
    let (mut chain, key) = start(true);
    let good = plan(&chain);
    let mut bad = good.clone();
    bad.notice.blocks = 1;
    let bad = signed(&chain, &key, bad, 1_001);
    assert_eq!(chain.commit(vec![bad]), [false]);
    {
        let view = chain.state().view();
        assert!(view.world().runtime_change_sets().iter().next().is_none());
        assert!(
            view.world()
                .smart_contract_state()
                .get(&certificate_path())
                .is_none()
        );
    }
    let retry = signed(&chain, &key, good, 1_002);
    assert!(queue_admits(&chain.state().view(), &retry));
    assert_eq!(chain.commit(vec![retry]), [true]);
}
