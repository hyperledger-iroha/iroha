//! Test-only scheduling consent, ordered signatures and canonical frame bounds.

use iroha_crypto::{Algorithm, HashOf, KeyPair};

use super::*;
use crate::{
    governance::anonymous_ballot::ParliamentCandidateTestingPolicyV1,
    isi::{
        InstructionBox, instruction_wire_id,
        parliament_candidate_activation::ScheduleParliamentCandidateActivationV1,
    },
    runtime::{
        definition::{DefinitionId, SelectionId},
        lifecycle::SelectionTransitionV1,
        taira_parliament_bootstrap::{
            TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1, TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1,
        },
    },
};

fn keys() -> [KeyPair; 4] {
    std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::Ed25519))
}

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32])))
}

fn plan() -> ParliamentCandidateActivationPlanV1 {
    ParliamentCandidateActivationPlanV1 {
        chain_id: ChainId::from("parliament-candidate-test"),
        network_id: network(10),
        change_set: ChangeSetV1 {
            network: network(10),
            root: RootScopeV1::Universal,
            predecessor: SelectionId([11; 32]),
            successor: SelectionId([12; 32]),
            effective_height: 20,
            publish: vec![],
            transitions: vec![SelectionTransitionV1::InstallStorage(DefinitionId(
                [13; 32],
            ))],
            qualification: Hash::new(b"candidate change evidence fixture").into(),
        },
        notice: RuntimeNoticeV1 {
            blocks: 5,
            ms: 2,
            approval_cushion_ms: 1,
        },
        committee: keys().map(|key| key.public_key().clone()),
        expires_at_unix_ms: 100_000,
    }
}

fn certificate() -> ParliamentCandidateActivationCertificateV1 {
    let plan = plan();
    let bytes = plan.signing_bytes().unwrap();
    let signatures = keys().map(|key| Signature::new(key.private_key(), &bytes));
    ParliamentCandidateActivationCertificateV1 { plan, signatures }
}

#[test]
fn genesis_grant_names_only_the_candidate_module_and_is_separate_from_policy() {
    let grant = parliament_candidate_activation_grant_v1();
    assert_eq!(grant.id(), parliament_candidate_activation_grant_id_v1());
    assert_eq!(grant.id().to_string(), "parliament_candidate_activation_v1");
    assert_eq!(
        grant.payload().get(),
        r#"{"module":"iroha.governance.parliament.anonymous.v1","version":1}"#
    );
    assert_ne!(
        grant.id(),
        ParliamentCandidateTestingPolicyV1::parameter_id()
    );
    assert!(ParliamentCandidateTestingPolicyV1::from_custom_parameter(&grant).is_err());
    let bytes = norito::encode_canonical(&grant).unwrap();
    assert_eq!(
        norito::decode_canonical::<CustomParameter>(&bytes).unwrap(),
        grant
    );
}

#[test]
fn plan_and_certificate_accept_exact_canonical_frames_only() {
    use ParliamentCandidateActivationErrorV1::{Encoding, TooLarge};
    let certificate = certificate();
    let mut bytes = certificate.plan.to_bytes().unwrap();
    assert_eq!(
        ParliamentCandidateActivationPlanV1::from_bytes(&bytes).unwrap(),
        certificate.plan
    );
    bytes.push(0);
    assert_eq!(
        ParliamentCandidateActivationPlanV1::from_bytes(&bytes),
        Err(Encoding)
    );
    let mut bytes = certificate.to_bytes().unwrap();
    assert_eq!(
        ParliamentCandidateActivationCertificateV1::from_bytes(&bytes).unwrap(),
        certificate
    );
    bytes.push(0);
    assert_eq!(
        ParliamentCandidateActivationCertificateV1::from_bytes(&bytes),
        Err(Encoding)
    );

    let maximum = PARLIAMENT_CANDIDATE_ACTIVATION_MAX_CERTIFICATE_BYTES_V1;
    assert!(check_size(maximum).is_ok());
    let oversized = vec![0; maximum + 1];
    assert_eq!(
        ParliamentCandidateActivationPlanV1::from_bytes(&oversized),
        Err(TooLarge)
    );
    assert_eq!(
        ParliamentCandidateActivationCertificateV1::from_bytes(&oversized),
        Err(TooLarge)
    );
}

#[test]
fn consent_uses_separate_signature_and_identity_domains() {
    let mut cert = certificate();
    let frame = cert.plan.to_bytes().unwrap();
    let signature = PARLIAMENT_CANDIDATE_ACTIVATION_SIGNATURE_DOMAIN_V1;
    let identity = PARLIAMENT_CANDIDATE_ACTIVATION_ID_DOMAIN_V1;
    assert_ne!(signature, identity);
    assert_ne!(identity, TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1);
    assert_ne!(signature, TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1);
    assert_eq!(
        cert.plan.signing_bytes().unwrap(),
        [signature, &frame].concat()
    );
    assert_eq!(
        Hash::new_from_chunks(&[identity, &frame]),
        Hash::prehashed(cert.plan.id().unwrap())
    );
    let foreign = [TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1, &frame].concat();
    cert.signatures[3] = Signature::new(keys()[3].private_key(), &foreign);
    assert_eq!(
        cert.verify(),
        Err(ParliamentCandidateActivationErrorV1::BadSignature(3))
    );
}

#[test]
fn changing_any_authorized_field_invalidates_the_certificate() {
    let original = certificate();
    let changed = |mutate: fn(&mut ParliamentCandidateActivationPlanV1)| {
        let mut cert = original.clone();
        mutate(&mut cert.plan);
        assert_ne!(original.plan.id().unwrap(), cert.plan.id().unwrap());
        assert!(matches!(
            cert.verify(),
            Err(ParliamentCandidateActivationErrorV1::BadSignature(_))
        ));
    };
    changed(|p| p.chain_id = ChainId::from("another-test-chain"));
    changed(|p| {
        p.network_id = network(11);
        p.change_set.network = p.network_id;
    });
    changed(|p| p.change_set.effective_height += 1);
    changed(|p| p.change_set.qualification[0] ^= 1);
    changed(|p| p.notice.ms += 1);
    changed(|p| p.committee.swap(0, 1));
    changed(|p| p.expires_at_unix_ms += 1);
}

#[test]
fn each_signature_must_verify_at_its_own_position() {
    use ParliamentCandidateActivationErrorV1::BadSignature;
    let mut cert = certificate();
    cert.signatures.swap(1, 2);
    assert_eq!(cert.verify(), Err(BadSignature(1)));
    cert.signatures.swap(1, 2);
    cert.signatures[3] = cert.signatures[0].clone();
    assert_eq!(cert.to_bytes(), Err(BadSignature(3)));
    let unsigned = norito::encode_canonical(&cert).unwrap();
    assert_eq!(
        ParliamentCandidateActivationCertificateV1::from_bytes(&unsigned),
        Err(BadSignature(3))
    );
}

#[test]
fn malformed_changes_and_repeated_roster_keys_are_refused_before_signing() {
    let refused = |mutate: fn(&mut ParliamentCandidateActivationPlanV1)| {
        let mut plan = plan();
        mutate(&mut plan);
        assert!(matches!(
            plan.signing_bytes(),
            Err(ParliamentCandidateActivationErrorV1::Shape(_))
        ));
        let bytes = norito::encode_canonical(&plan).unwrap();
        assert!(matches!(
            ParliamentCandidateActivationPlanV1::from_bytes(&bytes),
            Err(ParliamentCandidateActivationErrorV1::Shape(_))
        ));
    };
    refused(|p| p.change_set.root = RootScopeV1::DataSpace(Default::default()));
    refused(|p| p.change_set.network = network(99));
    refused(|p| p.change_set.successor = p.change_set.predecessor);
    refused(|p| p.change_set.transitions.clear());
    refused(|p| p.change_set.qualification = [0; 32]);
    refused(|p| p.change_set.effective_height = p.notice.blocks);
    refused(|p| p.notice.blocks = 0);
    refused(|p| p.expires_at_unix_ms = 0);
    refused(|p| p.committee[3] = p.committee[1].clone());
}

#[test]
fn certificate_json_has_an_exact_roster_and_no_additional_authority() {
    let cert = certificate();
    let json = norito::json::to_json(&cert).unwrap();
    assert_eq!(
        norito::json::from_str::<ParliamentCandidateActivationCertificateV1>(&json).unwrap(),
        cert
    );
    let mut value: norito::json::Value = norito::json::from_str(&json).unwrap();
    value
        .get_mut("plan")
        .unwrap()
        .get_mut("committee")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .pop();
    let short = norito::json::to_json(&value).unwrap();
    assert!(norito::json::from_str::<ParliamentCandidateActivationCertificateV1>(&short).is_err());
    let extra = json.replacen(
        "\"chain_id\":",
        "\"runtime_proposer\":null,\"chain_id\":",
        1,
    );
    assert!(norito::json::from_str::<ParliamentCandidateActivationCertificateV1>(&extra).is_err());
}

#[test]
fn scheduling_has_a_dedicated_round_trip_wire_identity() {
    let schedule = ScheduleParliamentCandidateActivationV1 {
        certificate: certificate(),
    };
    let instruction: InstructionBox = schedule.clone().into();
    let bytes = norito::encode_canonical(&instruction).unwrap();
    let decoded: InstructionBox = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(
        instruction_wire_id(&decoded),
        Some(ScheduleParliamentCandidateActivationV1::WIRE_ID)
    );
    assert_eq!(
        decoded
            .as_any()
            .downcast_ref::<ScheduleParliamentCandidateActivationV1>(),
        Some(&schedule)
    );
}

#[test]
fn local_budget_refusal_is_not_a_malformed_certificate() {
    let bytes = certificate().to_bytes().unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let error = norito::core::with_decode_limits_scope(limits, || {
        ParliamentCandidateActivationCertificateV1::from_bytes(&bytes)
    })
    .unwrap_err();
    assert!(
        matches!(error, ParliamentCandidateActivationErrorV1::Unavailable(_)),
        "{error:?}"
    );
    assert!(ParliamentCandidateActivationCertificateV1::from_bytes(&bytes).is_ok());
}
