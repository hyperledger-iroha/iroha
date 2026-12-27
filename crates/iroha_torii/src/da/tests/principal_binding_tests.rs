//! DA principal-binding tests for canonical authenticated HTTP envelopes.

use super::*;
/// Single-key fixtures have no controller lookup, even for off-chain authentication.
fn authenticate(
    request: &DaIngestRequest,
    principal: &crate::app_auth::VerifiedCanonicalRequest,
    expected_network_id: &NetworkId,
) -> Result<AuthenticatedDaIngest, (StatusCode, &'static str)> {
    authenticate_da_ingest_request(
        request,
        principal,
        expected_network_id,
        |_| true,
        || panic!("a single-key principal needs no controller record"),
        || panic!("no deferred primary signature"),
    )
}
fn verified_principal_for_request(
    request: &DaIngestRequest,
) -> crate::app_auth::VerifiedCanonicalRequest {
    let signer = request.signatures[0].signer.clone();
    crate::app_auth::VerifiedCanonicalRequest {
        account: request.owner.clone(),
        signer: signer.clone(),
        verified_signers: vec![signer],
        offchain_signing_key: false,
    }
}
#[test]
fn authenticated_da_principal_becomes_pin_owner() {
    let request = bound_sample_request();
    let principal = verified_principal_for_request(&request);
    let owner = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect("matching authenticated signer should admit DA ingest")
        .owner;
    assert_eq!(owner, request.owner);
}
#[test]
fn an_authenticated_ingest_verifies_its_witnesses_once() {
    // Review DA6: preparation takes the authentication's proof instead of verifying the
    // request's signatures a second time. Witnesses are counted at the verifier itself.
    let request = bound_sample_request();
    let principal = verified_principal_for_request(&request);
    let verified = iroha_data_model::da::ingest::da_witness_verification_count;
    let before = verified();
    let authenticated = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect("matching authenticated signer should admit DA ingest");
    assert_eq!(verified() - before, request.signatures.len());
    assert_eq!(
        authenticated.witnesses.authorization(),
        &request.authorization(),
        "the proof carries the authorization it verified"
    );
    prepare_da_manifest_request(&request, &authenticated.witnesses)
        .expect("an authenticated sample request prepares");
    assert_eq!(
        verified() - before,
        request.signatures.len(),
        "manifest preparation must not verify the witnesses again"
    );
}
/// Torii applies Core's owner rule to every owner class before any signature work: a
/// single-key owner's empty or repeated authorization set is refused by its keys as Core
/// refuses it (403), never answered 401 by the verifier (second review of B3, witness binding).
#[test]
fn a_single_key_owner_needs_exactly_one_binding_witness_before_any_signature_work() {
    let request = bound_sample_request();
    let principal = verified_principal_for_request(&request);
    let network = crate::signed_query_test_network_id();
    let verified = iroha_data_model::da::ingest::da_witness_verification_count;
    let before = verified();
    let refused = (
        StatusCode::FORBIDDEN,
        "DA ingest authorization witnesses do not satisfy the owner's controller",
    );
    let mut empty = request.clone();
    empty.signatures.clear();
    assert_eq!(
        authenticate(&empty, &principal, &network)
            .expect_err("an empty authorization binds no owner"),
        refused
    );
    let mut repeated = request.clone();
    repeated.signatures.push(repeated.signatures[0].clone());
    assert_eq!(
        authenticate(&repeated, &principal, &network)
            .expect_err("a single-key owner needs exactly one witness"),
        refused
    );
    assert_eq!(verified(), before, "no signature work before the key check");
}
#[test]
fn authenticated_da_principal_rejects_unrelated_submitter() {
    let request = sample_request();
    let unrelated = checked_fixture_ed25519_keypair(0x24);
    let principal = crate::app_auth::VerifiedCanonicalRequest {
        account: ALICE_ID.clone(),
        signer: unrelated.public_key().clone(),
        verified_signers: vec![unrelated.public_key().clone()],
        offchain_signing_key: false,
    };
    let err = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect_err("self-declared submitter must belong to the authenticated signer set");
    assert_eq!(err.0, StatusCode::FORBIDDEN);
    assert_eq!(
        err.1,
        "DA ingest authorization includes a signer outside the authenticated account witness"
    );
}
#[test]
fn authenticated_da_principal_rejects_metadata_owner_override() {
    let mut request = bound_sample_request();
    request.metadata.items.push(MetadataEntry::new(
        META_DA_REGISTRY_OWNER,
        BOB_ID.to_string().into_bytes(),
        MetadataVisibility::Public,
    ));
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let digest = request.signing_digest();
    request.signatures[0].signature = checked_signature(keypair.private_key(), &digest);
    let principal = verified_principal_for_request(&request);
    let err = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect_err("caller-controlled DA pin ownership must be rejected");
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        err.1,
        "metadata entry `da.registry.owner` is retired; pin ownership comes from the authenticated account"
    );
}
#[test]
fn authenticated_da_principal_rejects_invalid_self_signature() {
    let mut request = bound_sample_request();
    let principal = verified_principal_for_request(&request);
    request.sequence = request.sequence.saturating_add(1);
    let err = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect_err("the DA intent must remain bound to its declared submitter");
    assert_eq!(err.0, StatusCode::UNAUTHORIZED);
    assert_eq!(err.1, "DA ingest request signatures are invalid");
}
#[test]
fn authenticated_da_principal_rejects_same_label_different_genesis() {
    let mut request = bound_sample_request();
    let expected_network_id = crate::signed_query_test_network_id();
    request.network_id = iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
        iroha_data_model::block::BlockHeader,
    >::from_untyped_unchecked(
        Hash::prehashed([0xD1; 32]),
    ));
    let keypair = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let digest = request.signing_digest();
    request.signatures[0].signature = checked_signature(keypair.private_key(), &digest);
    let principal = verified_principal_for_request(&request);
    let err = authenticate(&request, &principal, &expected_network_id)
        .expect_err("a valid request for a same-label foreign genesis must fail closed");
    assert_eq!(err.0, StatusCode::FORBIDDEN);
    assert_eq!(err.1, "DA ingest request targets a different network");
}
#[test]
fn a_signing_key_principal_submits_its_controller_signed_da_authorization() {
    let mut request = sample_request();
    let controller = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    request.owner = AccountId::new(controller.public_key().clone());
    resign_sample_request(&mut request);
    let signing_key = checked_fixture_ed25519_keypair(0x51);
    let principal = crate::app_auth::VerifiedCanonicalRequest {
        account: request.owner.clone(),
        signer: signing_key.public_key().clone(),
        verified_signers: vec![signing_key.public_key().clone()],
        offchain_signing_key: true,
    };
    let owner = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect(
            "the account's signing key authenticates; its controller signs the DA authorization",
        )
        .owner;
    assert_eq!(owner, request.owner);
}
#[test]
fn a_signing_key_principal_cannot_carry_signatures_outside_its_controller() {
    let request = sample_request();
    let signing_key = checked_fixture_ed25519_keypair(0x51);
    let principal = crate::app_auth::VerifiedCanonicalRequest {
        account: ALICE_ID.clone(),
        signer: signing_key.public_key().clone(),
        verified_signers: vec![signing_key.public_key().clone()],
        offchain_signing_key: true,
    };
    let err = authenticate(&request, &principal, &crate::signed_query_test_network_id())
        .expect_err("DA signatures of a key outside the owner's controller stay refused");
    assert_eq!(err.0, StatusCode::FORBIDDEN);
    assert_eq!(
        err.1,
        "DA ingest authorization includes a signer outside the authenticated account witness"
    );
}
#[test]
fn controller_membership_follows_the_account_class() {
    let member = checked_fixture_ed25519_keypair(0x52);
    let outsider = checked_fixture_ed25519_keypair(0x53);
    let single = AccountId::new(member.public_key().clone());
    assert!(is_controller_member(&single, None, member.public_key()));
    assert!(!is_controller_member(&single, None, outsider.public_key()));
    let record = iroha_data_model::account::AccountController::Multisig(
        iroha_data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha_data_model::account::MultisigMember::new(member.public_key().clone(), 1)
                    .expect("multisig member"),
            ],
        )
        .expect("multisig policy"),
    );
    let multisig = AccountId::new_multisig(record.multisig_policy().unwrap().clone());
    assert!(is_controller_member(
        &multisig,
        Some(&record),
        member.public_key()
    ));
    assert!(!is_controller_member(
        &multisig,
        Some(&record),
        outsider.public_key()
    ));
    assert!(!is_controller_member(&multisig, None, member.public_key()));
}

fn multisig_policy_of(members: &[&KeyPair]) -> iroha_data_model::account::MultisigPolicy {
    iroha_data_model::account::MultisigPolicy::new(
        1,
        members
            .iter()
            .map(|key| {
                iroha_data_model::account::MultisigMember::new(key.public_key().clone(), 1)
                    .expect("multisig member")
            })
            .collect(),
    )
    .expect("multisig policy")
}
/// A DA request of the multisig account `policy` binds, signed by the fixture key `0x42`, and
/// the principal its off-chain signing key authenticates.
fn multisig_owner_request(
    policy: &iroha_data_model::account::MultisigPolicy,
) -> (DaIngestRequest, crate::app_auth::VerifiedCanonicalRequest) {
    let mut request = sample_request();
    request.owner = AccountId::new_multisig(policy.clone());
    resign_sample_request(&mut request);
    let signing_key = checked_fixture_ed25519_keypair(0x54);
    let principal = crate::app_auth::VerifiedCanonicalRequest {
        account: request.owner.clone(),
        signer: signing_key.public_key().clone(),
        verified_signers: vec![signing_key.public_key().clone()],
        offchain_signing_key: true,
    };
    (request, principal)
}
#[test]
fn a_multisig_owner_is_authorized_from_its_record_in_committed_state() {
    use iroha_data_model::account::AccountController;
    // Open item 22: a multisig owner's members come from its controller record, never from the
    // account ID.
    let signer = checked_fixture_keypair(vec![0x42; 32], Algorithm::Ed25519);
    let other = checked_fixture_ed25519_keypair(0x55);
    let refused = (
        StatusCode::FORBIDDEN,
        "DA ingest authorization includes a signer outside the authenticated account witness",
    );

    let policy = multisig_policy_of(&[&signer, &other]);
    let (request, principal) = multisig_owner_request(&policy);
    let record = AccountController::multisig(policy);
    let mut reads = 0;
    let owner = authenticate_da_ingest_request(
        &request,
        &principal,
        &crate::signed_query_test_network_id(),
        |_| true,
        || {
            reads += 1;
            Some(&record)
        },
        || panic!("no deferred primary signature"),
    )
    .expect("a member of the recorded policy signs the DA authorization")
    .owner;
    assert_eq!(owner, request.owner);
    assert_eq!(reads, 1);
    let foreign = AccountController::multisig(multisig_policy_of(&[&other]));

    let error = authenticate_da_ingest_request(
        &request,
        &principal,
        &crate::signed_query_test_network_id(),
        |_| true,
        || Some(&foreign),
        || panic!("no deferred primary signature"),
    )
    .expect_err("a signer outside the recorded policy is refused");
    assert_eq!(error, refused);

    let error = authenticate_da_ingest_request(
        &request,
        &principal,
        &crate::signed_query_test_network_id(),
        |_| true,
        || None,
        || panic!("no deferred primary signature"),
    )
    .expect_err("a multisig owner without a record admits no signer");
    assert_eq!(error, refused);
}

/// A 2-of-2 owner whose two members both authenticate the request and sign the pin scope,
/// while only one signs the ingest authorization, is refused at authentication, before the
/// handler persists anything: Core refuses that authorization as `UnauthorizedOwner` at every
/// proposal (review finding 4). With both members on the authorization it is admitted. A
/// signing-key principal's sets meet the same threshold, and an unregistered owner is refused.
#[test]
fn a_multisig_owner_needs_its_threshold_on_both_witness_sets_before_anything_is_persisted() {
    let members = [
        checked_fixture_ed25519_keypair(0x61),
        checked_fixture_ed25519_keypair(0x62),
    ];
    use iroha_data_model::account::AccountController;
    let record = AccountController::Multisig(
        iroha_data_model::account::MultisigPolicy::new(
            2,
            members
                .iter()
                .map(|member| {
                    iroha_data_model::account::MultisigMember::new(member.public_key().clone(), 1)
                        .expect("multisig member")
                })
                .collect(),
        )
        .expect("2-of-2 policy"),
    );
    let owner = AccountId::new_multisig(record.multisig_policy().unwrap().clone());
    let controller = |account: &AccountId| {
        assert_eq!(account, &owner);
        Some(record.clone())
    };
    let signed = |authorization_signers: &[&KeyPair], scope_signers: &[&KeyPair]| {
        let mut request = sample_request();
        request.owner = owner.clone();
        request.signatures = authorization_signers
            .iter()
            .map(|key| DaIngestSignatureV1 {
                signer: key.public_key().clone(),
                signature: checked_signature(key.private_key(), &request.signing_digest()),
            })
            .collect();
        request
            .signatures
            .sort_by(|left, right| left.signer.cmp(&right.signer));
        let scope = DaPinScopeV1::new(
            &request.authorization(),
            StorageTicketId::new([0x63; 32]),
            ManifestDigest::new([0x64; 32]),
            None,
        );
        let proposal = DaPinScopeProposalV1::new(scope, BlobDigest::new([0x65; 32]));
        for key in scope_signers {
            push_pin_scope_witness(&mut request, &proposal, key);
        }
        request
    };
    let mut both = members
        .iter()
        .map(|member| member.public_key().clone())
        .collect::<Vec<_>>();
    both.sort();
    let principal = crate::app_auth::VerifiedCanonicalRequest {
        account: owner.clone(),
        signer: both[0].clone(),
        verified_signers: both.clone(),
        offchain_signing_key: false,
    };
    let network = crate::signed_query_test_network_id();
    let read = |request: &DaIngestRequest,
                principal: &crate::app_auth::VerifiedCanonicalRequest| {
        authenticate_da_ingest_request(
            request,
            principal,
            &network,
            |_| true,
            || Some(&record),
            || panic!("no deferred primary signature"),
        )
    };
    let all = [&members[0], &members[1]];
    let short = signed(&[&members[0]], &all);
    let err = read(&short, &principal)
        .expect_err("an authorization below the owner's threshold is refused at ingest");
    assert_eq!(
        err,
        (
            StatusCode::FORBIDDEN,
            "DA ingest authorization witnesses do not satisfy the owner's controller"
        )
    );
    assert_eq!(
        iroha_core::da::check_pin_owner_witnesses(
            &owner,
            &short.signatures,
            Some(&short.pin_scope_signatures),
            |_| true,
            controller,
        ),
        Err(iroha_core::da::PinOwnerWitnessRefusal::UnauthorizedOwner),
        "Core's owner rule refuses the same sets"
    );
    let full = signed(&all, &all);
    assert_eq!(
        read(&full, &principal)
            .expect("both members on both sets meet the threshold")
            .owner,
        owner
    );
    let unregistered = authenticate_da_ingest_request(
        &full,
        &principal,
        &network,
        |_| false,
        || Some(&record),
        || panic!("no deferred primary signature"),
    )
    .expect_err("an unregistered owner is refused at ingest");
    assert_eq!(
        unregistered,
        (
            StatusCode::FORBIDDEN,
            "DA ingest owner is not registered or has no recorded controller"
        )
    );
    // A signing-key principal's witness is the request's own controller signatures; one
    // member on both sets is a member but below the threshold.
    let signing_key = checked_fixture_ed25519_keypair(0x66);
    let signing_key_principal = crate::app_auth::VerifiedCanonicalRequest {
        account: owner.clone(),
        signer: signing_key.public_key().clone(),
        verified_signers: vec![signing_key.public_key().clone()],
        offchain_signing_key: true,
    };
    let one_member = signed(&[&members[0]], &[&members[0]]);
    assert_eq!(
        read(&one_member, &signing_key_principal)
            .expect_err("one member of a 2-of-2 owner is below its threshold"),
        (
            StatusCode::FORBIDDEN,
            "DA ingest authorization witnesses do not satisfy the owner's controller"
        )
    );
    read(&full, &signing_key_principal)
        .expect("both members meet the threshold for a signing-key principal");
    // No off-chain signer, even on a threshold-satisfying request, supplies
    // a missing, single-key or unrelated record. Check both principal paths.
    let wrong_kind = AccountController::Single(members[0].public_key().clone());
    let wrong_policy = AccountController::Multisig(
        iroha_data_model::account::MultisigPolicy::new(
            1,
            record.multisig_policy().unwrap().members().to_vec(),
        )
        .unwrap(),
    );
    for caller in [&principal, &signing_key_principal] {
        for stored in [None, Some(&wrong_kind), Some(&wrong_policy)] {
            let error = authenticate_da_ingest_request(
                &full,
                caller,
                &network,
                |_| true,
                || stored,
                || panic!("a missing controller cannot enter deferred verification"),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN);
        }
    }
    let outsider = checked_fixture_ed25519_keypair(0x67);
    let outside = [&members[0], &outsider];
    for request in [signed(&outside, &outside), signed(&all, &outside)] {
        let error = read(&request, &signing_key_principal).unwrap_err();
        assert_eq!(error.0, StatusCode::FORBIDDEN);
    }
    // A stored intent of the short authorization, such as one stored before Torii applied the
    // rule at ingest, fails the owner's rule and is released by a retry; the full one does not,
    // and an unknown owner is no verdict (second review of B3, stored owner binding).
    let stored = |request: &DaIngestRequest| {
        let scope = DaPinScopeV1::new(
            &request.authorization(),
            StorageTicketId::new([0x63; 32]),
            ManifestDigest::new([0x64; 32]),
            None,
        );
        build_da_pin_intent(request, request.pin_scope_authorization(scope))
    };
    assert!(pin_intent_fails_owner_rule(
        &stored(&short),
        |_| true,
        controller
    ));
    assert!(!pin_intent_fails_owner_rule(
        &stored(&full),
        |_| true,
        controller
    ));
    assert!(!pin_intent_fails_owner_rule(
        &stored(&short),
        |_| false,
        controller
    ));
    // A pin-scope set naming one member twice reaches no two-of-two threshold.
    let mut repeated_scope = full.clone();
    repeated_scope.pin_scope_signatures = vec![
        full.pin_scope_signatures[0].clone(),
        full.pin_scope_signatures[0].clone(),
    ];
    assert!(pin_intent_fails_owner_rule(
        &stored(&repeated_scope),
        |_| true,
        controller
    ));
}

/// A bad Ed25519 scope signature wins even when this node cannot verify the
/// ML-DSA member of the primary set. A good scope never clears the deferral.
#[test]
fn a_deferred_primary_still_refuses_a_bad_issued_scope() {
    use iroha_data_model::account::{AccountController, MultisigMember, MultisigPolicy};
    let ed = checked_fixture_ed25519_keypair(0x89);
    let ml = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    let mut request = sample_request();
    request.blob_class = BlobClass::NexusLaneSidecar;
    // The off-chain principal's members come from the owner's committed record.
    let owner_record = AccountController::Multisig(
        MultisigPolicy::new(
            2,
            [&ed, &ml]
                .into_iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
                .collect(),
        )
        .unwrap(),
    );
    request.owner = AccountId::new_multisig(owner_record.multisig_policy().unwrap().clone());
    request.signatures.clear();
    for key in [&ed, &ml] {
        request.try_add_signature(key).unwrap();
    }
    let operator = checked_fixture_ed25519_keypair(0x8A);
    let spool = tempdir().unwrap();
    let (candidate, proof_scheme) = assigned_receipt_candidate(spool.path(), &request, &operator);
    let receipt = persistence::load_or_create_da_ingest_signed_receipt(
        spool.path(),
        &request,
        operator.public_key(),
        &candidate,
    )
    .unwrap();
    let record = receipt.commitment_record(request.sequence, proof_scheme);
    let issued = |retry: &DaIngestRequest| {
        persistence::issued_da_commitment(spool.path(), retry, operator.public_key()).unwrap()
    };
    assert_eq!(issued(&request), Some(record.clone()));
    let scope =
        build_da_pin_scope(&request, receipt.storage_ticket, receipt.manifest_hash).unwrap();
    let proposal = DaPinScopeProposalV1::new(scope.clone(), record.pin_scope_digest());
    for key in [&ed, &ml] {
        request.try_add_pin_scope_signature(&proposal, key).unwrap();
    }
    let offchain = checked_fixture_ed25519_keypair(0x8C);
    let principal = crate::app_auth::VerifiedCanonicalRequest {
        account: request.owner.clone(),
        signer: offchain.public_key().clone(),
        verified_signers: vec![offchain.public_key().clone()],
        offchain_signing_key: true,
    };
    authenticate_da_ingest_request(
        &request,
        &principal,
        &request.network_id,
        |_| true,
        || Some(&owner_record),
        || panic!("no deferred primary signature"),
    )
    .unwrap();
    let missing =
        iroha_crypto::Error::UnsupportedImplementation(iroha_crypto::UnsupportedImplementation {
            algorithm: Algorithm::MlDsa,
            operation: iroha_crypto::CryptoOperation::VerifySignature,
        });
    let deferred = da_witness_failure(&missing, (StatusCode::UNAUTHORIZED, "invalid"), "missing");
    assert_eq!(
        da_ingest_witness_refusal(&request, deferred, || issued(&request)),
        deferred
    );
    request
        .pin_scope_signatures
        .iter_mut()
        .find(|w| &w.signer == ed.public_key())
        .unwrap()
        .signature = checked_signature(ed.private_key(), b"another scope");
    let full = submitted_pin_scope_authorization(&request, scope, &record.pin_scope_digest())
        .expect_err("a full verifier refuses the bad signature");
    assert_eq!(full.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        da_ingest_witness_refusal(&request, deferred, || issued(&request)),
        (full.0, full.1.as_str())
    );
    let empty = tempdir().unwrap();
    assert_eq!(
        da_ingest_witness_refusal(&request, deferred, || persistence::issued_da_commitment(
            empty.path(),
            &request,
            operator.public_key()
        )
        .unwrap()),
        deferred
    );
}
