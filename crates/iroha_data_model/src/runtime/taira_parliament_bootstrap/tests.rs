//! Canonical encoding, exact roster signatures and complete plan binding.

use super::*;
use iroha_crypto::{Algorithm, HashOf, KeyPair};

use crate::{
    isi::{
        InstructionBox, instruction_wire_id,
        taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1,
    },
    runtime::{
        definition::{DefinitionDescriptorV1, SelectionId, StorageDescriptorV1, StorageShapeV1},
        lifecycle::SelectionTransitionV1,
        taira_activation::{TAIRA_ACTIVATION_ID_DOMAIN_V1, TAIRA_ACTIVATION_SIGNATURE_DOMAIN_V1},
        taira_read_scope::{TAIRA_READ_SCOPE_ID_DOMAIN_V1, TAIRA_READ_SCOPE_SIGNATURE_DOMAIN_V1},
    },
};

fn keys() -> [KeyPair; 4] {
    std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::Ed25519))
}

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32])))
}

fn proposer() -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn plan() -> TairaParliamentBootstrapPlanV1 {
    let storage = DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
        namespace: "world.parliament_anonymous_attempts".into(),
        shape: StorageShapeV1::Cell,
        value: crate::runtime::definition::SchemaV1::Codec("norito:test@1.0.0".into()),
        initial: None,
        invariants: [7; 32],
        projection: crate::runtime::definition::ProjectionV1::BareNorito,
    });
    let id = storage.id().unwrap();
    TairaParliamentBootstrapPlanV1 {
        version: TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        chain_id: ChainId::from("taira-parliament-bootstrap-test"),
        network_id: network(10),
        operation_id: [11; 32],
        change_set: ChangeSetV1 {
            network: network(10),
            root: RootScopeV1::Universal,
            predecessor: SelectionId([12; 32]),
            successor: SelectionId([13; 32]),
            effective_height: 20,
            publish: vec![storage],
            transitions: vec![SelectionTransitionV1::InstallStorage(id)],
            qualification: [18; 32],
        },
        notice: RuntimeNoticeV1 {
            blocks: 5,
            ms: 1,
            approval_cushion_ms: 1,
        },
        committee: keys().map(|key| key.public_key().clone()),
        expires_at_unix_ms: 100_000,
        authorization_digest: TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        release_digest: [20; 32],
        source_closure_digest: [21; 32],
        runtime_proposer: proposer(),
    }
}

fn certificate() -> TairaParliamentBootstrapCertificateV1 {
    let plan = plan();
    let bytes = plan.signing_bytes().unwrap();
    let signatures = keys().map(|key| Signature::new(key.private_key(), &bytes));
    TairaParliamentBootstrapCertificateV1 { plan, signatures }
}

#[test]
fn plan_and_certificate_round_trip_only_as_exact_canonical_frames() {
    let plan = plan();
    let bytes = plan.to_bytes().unwrap();
    assert_eq!(
        TairaParliamentBootstrapPlanV1::from_bytes(&bytes).unwrap(),
        plan
    );
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(TairaParliamentBootstrapPlanV1::from_bytes(&trailing).is_err());

    let certificate = certificate();
    certificate.verify().unwrap();
    let bytes = certificate.to_bytes().unwrap();
    assert_eq!(
        TairaParliamentBootstrapCertificateV1::from_bytes(&bytes).unwrap(),
        certificate
    );
    let mut trailing = bytes;
    trailing.push(0);
    assert!(TairaParliamentBootstrapCertificateV1::from_bytes(&trailing).is_err());
}

#[test]
fn every_signature_must_verify_in_its_own_roster_slot() {
    let good = certificate();
    let mut swapped = good.clone();
    swapped.signatures.swap(0, 1);
    assert_eq!(
        swapped.verify(),
        Err(TairaParliamentBootstrapErrorV1::BadSignature(0))
    );
    let mut repeated = good.clone();
    repeated.signatures[3] = repeated.signatures[0].clone();
    assert_eq!(
        repeated.verify(),
        Err(TairaParliamentBootstrapErrorV1::BadSignature(3))
    );
    let mut changed = good;
    changed.plan.runtime_proposer = AccountId::new(keys()[0].public_key().clone());
    assert_eq!(
        changed.verify(),
        Err(TairaParliamentBootstrapErrorV1::BadSignature(0))
    );
}

/// A network whose validators vote with ML-DSA-65 signs the same plan with the same four seats.
/// The keys and signatures are much larger than BLS or Ed25519 and must fit the certificate limit.
#[test]
fn four_ml_dsa_validators_sign_the_plan_within_the_size_limit() {
    let keys: [KeyPair; 4] =
        std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::MlDsa));
    let mut plan = plan();
    plan.committee = keys.each_ref().map(|key| key.public_key().clone());
    let message = plan.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &message));
    let certificate = TairaParliamentBootstrapCertificateV1 { plan, signatures };
    certificate.verify().unwrap();
    let bytes = certificate.to_bytes().unwrap();
    assert!(bytes.len() < TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1);
    assert_eq!(
        TairaParliamentBootstrapCertificateV1::from_bytes(&bytes).unwrap(),
        certificate
    );

    let mut swapped = certificate;
    swapped.signatures.swap(0, 1);
    assert_eq!(
        swapped.verify(),
        Err(TairaParliamentBootstrapErrorV1::BadSignature(0))
    );
}

#[test]
fn plan_id_and_signature_cover_every_field() {
    let base = plan();
    let base_id = base.id().unwrap();
    let base_signed = base.signing_bytes().unwrap();
    let mut other_change = base.change_set.clone();
    other_change.effective_height += 1;
    let mut other_committee = base.committee.clone();
    other_committee.swap(0, 1);
    let mutations: Vec<TairaParliamentBootstrapPlanV1> = vec![
        TairaParliamentBootstrapPlanV1 {
            chain_id: ChainId::from("another"),
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            network_id: network(11),
            change_set: ChangeSetV1 {
                network: network(11),
                ..base.change_set.clone()
            },
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            operation_id: [99; 32],
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            change_set: other_change,
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            notice: RuntimeNoticeV1 {
                blocks: 6,
                ..base.notice
            },
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            committee: other_committee,
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            expires_at_unix_ms: 100_001,
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            release_digest: [99; 32],
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            source_closure_digest: [99; 32],
            ..base.clone()
        },
        TairaParliamentBootstrapPlanV1 {
            runtime_proposer: AccountId::new(keys()[1].public_key().clone()),
            ..base.clone()
        },
    ];
    for changed in mutations {
        assert_ne!(changed.id().unwrap(), base_id);
        assert_ne!(changed.signing_bytes().unwrap(), base_signed);
    }
}

#[test]
fn shape_rules_refuse_what_core_must_never_see() {
    let refused = |change: &dyn Fn(&mut TairaParliamentBootstrapPlanV1)| {
        let mut plan = plan();
        change(&mut plan);
        assert!(plan.validate().is_err());
    };
    refused(&|plan| plan.version = 2);
    refused(&|plan| plan.authorization_digest = [19; 32]);
    refused(&|plan| plan.change_set.root = RootScopeV1::DataSpace(Default::default()));
    refused(&|plan| plan.change_set.network = network(99));
    refused(&|plan| plan.change_set.successor = plan.change_set.predecessor);
    refused(&|plan| plan.change_set.transitions.clear());
    refused(&|plan| plan.notice.blocks = 0);
    refused(&|plan| plan.change_set.effective_height = 1);
    refused(&|plan| plan.expires_at_unix_ms = 0);
    refused(&|plan| plan.operation_id = [0; 32]);
    refused(&|plan| plan.change_set.qualification = [0; 32]);
    refused(&|plan| plan.release_digest = [0; 32]);
    refused(&|plan| plan.source_closure_digest = [0; 32]);
    refused(&|plan| plan.committee[3] = plan.committee[0].clone());
}

#[test]
fn a_plan_can_activate_definitions_already_published_on_its_root() {
    let mut plan = plan();
    plan.change_set.publish.clear();
    let bytes = plan.to_bytes().unwrap();
    assert_eq!(
        TairaParliamentBootstrapPlanV1::from_bytes(&bytes).unwrap(),
        plan
    );
}

/// A signature over this plan is never a signature over another Taira plan, and the plan
/// identities never share a preimage prefix.
#[test]
fn the_signature_and_identity_domains_are_this_transition_s_own() {
    let signatures = [
        TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1,
        TAIRA_ACTIVATION_SIGNATURE_DOMAIN_V1,
        TAIRA_READ_SCOPE_SIGNATURE_DOMAIN_V1,
    ];
    let identities = [
        TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1,
        TAIRA_ACTIVATION_ID_DOMAIN_V1,
        TAIRA_READ_SCOPE_ID_DOMAIN_V1,
    ];
    for domains in [signatures, identities] {
        for (index, domain) in domains.iter().enumerate() {
            assert!(!domains[index + 1..].contains(domain));
        }
    }
    assert!(
        plan()
            .signing_bytes()
            .unwrap()
            .starts_with(TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1)
    );
}

#[test]
fn the_instruction_keeps_its_own_wire_id_and_frame() {
    let schedule = ScheduleTairaParliamentBootstrapV1 {
        certificate: certificate(),
    };
    let instruction: InstructionBox = schedule.clone().into();
    assert_eq!(
        instruction_wire_id(&instruction),
        Some(ScheduleTairaParliamentBootstrapV1::WIRE_ID)
    );
    assert_eq!(
        instruction
            .as_any()
            .downcast_ref::<ScheduleTairaParliamentBootstrapV1>(),
        Some(&schedule)
    );
}

#[test]
fn certificate_json_keeps_exactly_four_roster_items() {
    let certificate = certificate();
    let json = norito::json::to_json(&certificate).unwrap();
    assert_eq!(
        norito::json::from_str::<TairaParliamentBootstrapCertificateV1>(&json).unwrap(),
        certificate
    );
}

#[test]
fn certificate_decoder_retains_enclosing_resource_refusal() {
    let bytes = certificate().to_bytes().unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let error = norito::core::with_decode_limits_scope(limits, || {
        TairaParliamentBootstrapCertificateV1::from_bytes(&bytes)
    })
    .unwrap_err();
    assert!(
        matches!(error, TairaParliamentBootstrapErrorV1::Unavailable(_)),
        "{error:?}"
    );
    assert!(TairaParliamentBootstrapCertificateV1::from_bytes(&bytes).is_ok());
}

#[test]
fn taira_2536_scope_is_bound_to_one_owner_decision() {
    use crate::governance::anonymous_ballot::ParliamentNetworkBootstrapV1;
    use sha2::{Digest, Sha256};
    let decision = include_bytes!(
        "../../../../../specs/runtime/owner-authorization-parliament-bootstrap-2536-20261228.json"
    );
    let digest: [u8; 32] = Sha256::digest(decision).into();
    let superseded = include_bytes!(
        "../../../../../specs/runtime/owner-authorization-parliament-bootstrap-2536-20261226.json"
    );
    let revoked: [u8; 32] = Sha256::digest(superseded).into();
    assert_ne!(digest, revoked);
    assert_eq!(
        TAIRA_2536_NOTICE,
        RuntimeNoticeV1 {
            blocks: 1,
            ms: 1_800_000,
            approval_cushion_ms: 0,
        }
    );
    assert_eq!(digest, TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1);
    let recorded = ParliamentNetworkBootstrapV1 {
        authorization_digest: digest,
        plan: [7; 32],
    };
    assert!(recorded.is_recognized());
    assert!(
        !ParliamentNetworkBootstrapV1 {
            plan: [0; 32],
            ..recorded
        }
        .is_recognized()
    );
    let mut p = plan();
    p.authorization_digest = digest;
    assert!(p.signing_bytes().is_err(), "different genesis");
    p.chain_id = ChainId::from("fc56984b-2be7-431d-840e-21514d1883f0");
    p.network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_2536_NETWORK,
    )));
    p.change_set.network = p.network_id;
    p.change_set.predecessor = SelectionId(TAIRA_2536_PREDECESSOR);
    p.notice = TAIRA_2536_NOTICE;
    // Compare the public commitment without retaining the live account in this fixture.
    assert!(p.matches_2536_decision(TAIRA_2536_PROPOSER_SHA256));
    let mut stale = p.clone();
    stale.authorization_digest = revoked;
    assert!(!stale.matches_2536_decision(TAIRA_2536_PROPOSER_SHA256));
    assert!(
        !ParliamentNetworkBootstrapV1 {
            authorization_digest: revoked,
            plan: [1; 32]
        }
        .is_recognized()
    );
    stale.notice = RuntimeNoticeV1 {
        blocks: 100,
        ms: 86_400_000,
        approval_cushion_ms: 3_600_000,
    };
    assert!(!stale.matches_2536_decision(TAIRA_2536_PROPOSER_SHA256));
    stale.authorization_digest = digest;
    assert!(!stale.matches_2536_decision(TAIRA_2536_PROPOSER_SHA256));
    assert!(
        p.signing_bytes().is_err(),
        "synthetic proposer cannot sign a live plan"
    );
    for change in [
        |p: &mut TairaParliamentBootstrapPlanV1| p.chain_id = ChainId::from("other-chain"),
        |p: &mut TairaParliamentBootstrapPlanV1| p.network_id = network(9),
        |p: &mut TairaParliamentBootstrapPlanV1| p.notice.ms -= 1,
        |p: &mut TairaParliamentBootstrapPlanV1| p.notice.blocks += 1,
        |p: &mut TairaParliamentBootstrapPlanV1| p.notice.approval_cushion_ms += 1,
        |p: &mut TairaParliamentBootstrapPlanV1| p.change_set.predecessor.0[1] ^= 1,
        |p: &mut TairaParliamentBootstrapPlanV1| {
            p.authorization_digest = TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
        },
    ] {
        let mut wrong = p.clone();
        change(&mut wrong);
        assert!(!wrong.matches_2536_decision(TAIRA_2536_PROPOSER_SHA256));
        assert!(wrong.validate().is_err());
    }
}

#[test]
fn committed_2536_receipt_authenticates_the_exact_plan_and_four_signatures() {
    use crate::governance::anonymous_ballot::ParliamentNetworkBootstrapV1;
    use sha2::{Digest, Sha256};
    // Canonical public InstructionBox of the sole transaction in Taira 2536 block 2,282.
    let bytes = include_bytes!("taira-2536-block-2282.nrt");
    assert_eq!(
        hex::encode(Sha256::digest(bytes)),
        "6e9dae8b5d709e24165d93b28b386157be99585508545c20995a9e1e96519c18"
    );
    let instruction: InstructionBox = norito::decode_canonical(bytes).expect("public instruction");
    assert_eq!(
        norito::encode_canonical(&instruction).unwrap(),
        bytes.as_slice()
    );
    let cert = &instruction
        .as_any()
        .downcast_ref::<ScheduleTairaParliamentBootstrapV1>()
        .expect("Parliament schedule")
        .certificate;
    let p = &cert.plan;
    assert!(p.matches_2536_decision(TAIRA_2536_PROPOSER_SHA256));
    assert_eq!(
        hex::encode(p.id().unwrap()),
        "4b517b5da45f210ceaef63cba0b16e0f97bdc9740957714bf65c9f253392d25b"
    );
    assert_eq!(
        p.authorization_digest,
        TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
    );
    assert_eq!(p.change_set.effective_height, 2291);
    assert_eq!(
        p.notice,
        RuntimeNoticeV1 {
            blocks: 1,
            ms: 1_800_000,
            approval_cushion_ms: 0
        }
    );
    let frame = cert.to_bytes().expect("verify all four signatures");
    assert_eq!(
        TairaParliamentBootstrapCertificateV1::from_bytes(&frame).unwrap(),
        *cert
    );
    let purpose = ParliamentNetworkBootstrapV1 {
        authorization_digest: p.authorization_digest,
        plan: p.id().unwrap(),
    };
    assert!(purpose.is_recognized());
    let mut altered = cert.clone();
    altered.plan.change_set.effective_height += 1;
    assert!(altered.to_bytes().is_err());
}

#[test]
fn the_operator_rule_is_for_later_networks_on_the_taira_chain_only() {
    use crate::governance::anonymous_ballot::ParliamentNetworkBootstrapV1;
    use sha2::{Digest, Sha256};
    let rule = include_bytes!(
        "../../../../../specs/runtime/parliament-bootstrap-genesis-operator-v1.json"
    );
    let digest: [u8; 32] = Sha256::digest(rule).into();
    assert_eq!(
        digest,
        GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
    );
    let recorded = ParliamentNetworkBootstrapV1 {
        authorization_digest: digest,
        plan: [7; 32],
    };
    assert!(recorded.is_recognized());
    assert!(
        !ParliamentNetworkBootstrapV1 {
            plan: [0; 32],
            ..recorded
        }
        .is_recognized()
    );

    let mut p = plan();
    p.authorization_digest = digest;
    assert!(p.validate().is_err(), "another chain");
    p.chain_id = ChainId::from(TAIRA_CHAIN);
    p.validate()
        .expect("Core joins the plan to the genesis operator");
    // The rule cannot replace the recorded decision of 2536.
    p.network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_2536_NETWORK,
    )));
    p.change_set.network = p.network_id;
    assert!(p.validate().is_err());
}
