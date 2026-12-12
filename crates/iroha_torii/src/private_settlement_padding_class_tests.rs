//! Route tests of the governed audit capsule padding class on the share and upload handlers.
//!
//! One certified test chain carries a live private-settlement committee (four BLS keys on a
//! fixed lane, each a live Committee-role consensus key), governed pools whose audit policies
//! differ in class or roster, and a committed private-settlement policy whose mask permits
//! `KiB16` and `KiB64` only and whose capsule byte cap admits a one-auditor `KiB64` envelope.
//! Genesis may not replace the limits in force, so it schedules these limits, and they come
//! into force at the start of the context height at which every test reads.
//! Material is built here with every binding recomputed and every certificate re-signed.
//!
//! Fixture proofs are opaque, so no request here reaches a signed share or a promotion. Each
//! wrong-class request is paired with a correct-class twin that differs only in the class and
//! the bindings recomputed for it. The twin passes shape, Torii policy (mask and byte cap),
//! committee authority and entitlement and ends at a later, different site: the share
//! precheck one byte short of the store's capacity (507), or the upload's missing provisional
//! copy (404). The tests establish that site by checking the earlier gates on the same
//! committed view and calling the store directly afterwards.
//!
//! A class the mask in force excludes is refused twice over: by the Torii mask check on the
//! request, and behind it by committed-state entitlement, which judges the class of the audit
//! policy that pool governance authenticates by digest. Each route checks both on the same
//! committed view.

use super::*;
use iroha_core::{
    private_settlement::sidecar_store::private_settlement_empty_store_admission_bytes_for_tests_v1,
    state::World,
    sumeragi::test_chain::{
        CertifiedTestChain, InstalledPrivateSettlementPoolV1, TestChainConfig,
        install_private_settlement_committee_and_pools_v1,
    },
};
use iroha_crypto::{Algorithm, HashOf, HybridKeyPair, KeyPair, Signature};
use iroha_data_model::{
    asset::AssetDefinitionId,
    nexus::{
        PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1, PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1,
        PrivateSettlementAuditAadV1, PrivateSettlementAuditCapsuleV1,
        PrivateSettlementAuditPolicyBodyV1, PrivateSettlementAuditPolicyV1,
        PrivateSettlementAuditorV1, PrivateSettlementCapsulePaddingV1,
        PrivateSettlementCommitteeAuthorityV1, PrivateSettlementHybridPublicKeyV1,
        PrivateSettlementPoolGovernanceLifecycleV1, PrivateSettlementPoolGovernanceV1,
        PrivateSettlementProofProfileV1, PrivateSettlementProofStatementV1,
        PrivateSettlementProvisionalLegMaterialV1, PrivateSettlementSidecarAvailabilityBodyV1,
        PrivateSettlementSidecarAvailabilityV1, PrivateSettlementValidationError,
        PrivateSettlementWrappedDekV1, private_settlement_capsule_canonical_upper_bound_v1,
    },
    parameter::Parameter,
    privacy::{
        PrivacyCommitmentV1, PrivacyPoolIdV1, PrivateSettlementPolicyUpdateV1,
        PrivateSettlementPolicyV1, PrivateSettlementValidityLimitsV1,
    },
};
use iroha_model_base::{domain::DomainId, peer::PeerId};
use iroha_test_samples::private_settlement::{
    finalization_delta_v1, finalization_manifest_v1, finalization_route_v1,
};
use tower::ServiceExt as _;

const CONTEXT_HEIGHT: u64 = 2;
const EXPIRY_HEIGHT: u64 = 100;
const KIB4: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB4;
const KIB16: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB16;
const KIB64: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB64;

/// The committed private-settlement limits: `KiB16` and `KiB64` permitted, `KiB4` excluded,
/// and the smallest capsule byte cap the limits admit for one-auditor `KiB64` envelopes.
fn class_limits() -> PrivateSettlementValidityLimitsV1 {
    PrivateSettlementValidityLimitsV1 {
        capsule_padding_classes: 0b0110,
        max_capsule_bytes: private_settlement_capsule_canonical_upper_bound_v1(
            u64::try_from(KIB64.plaintext_bytes()).expect("class bytes fit u64"),
            1,
        ),
        ..PrivateSettlementValidityLimitsV1::protocol_default()
    }
}

/// Leg 0's output commitments in [`finalization_delta_v1`].
fn class_outputs() -> Vec<PrivacyCommitmentV1> {
    (0_u8..3)
        .map(|slot| PrivacyCommitmentV1::new([0x20 + slot; 32]))
        .collect()
}

/// Four BLS committee keys in ascending peer order, and their authority on leg 0's route.
fn class_committee() -> (PrivateSettlementCommitteeAuthorityV1, Vec<KeyPair>) {
    // Seeds other than the certified chain's own validators, whose consensus keys signed
    // genesis registers under its own identifiers.
    let mut keys = (0_u8..4)
        .map(|index| KeyPair::from_seed(vec![0xB0 + index; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| PeerId::from(key.public_key().clone()));
    let validators = keys
        .iter()
        .map(|key| PeerId::from(key.public_key().clone()))
        .collect::<Vec<_>>();
    let authority = PrivateSettlementCommitteeAuthorityV1 {
        route: finalization_route_v1(0),
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops: keys
            .iter()
            .map(|key| iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("PoP"))
            .collect(),
    };
    (authority, keys)
}

/// A policy of lineage `lineage` on leg 0's route with `auditors` governed auditors.
fn class_policy(
    lineage: u8,
    padding: PrivateSettlementCapsulePaddingV1,
    auditors: u8,
    roster_seed: u8,
) -> PrivateSettlementAuditPolicyV1 {
    let mut roster = (0..auditors)
        .map(|index| {
            let signing = KeyPair::from_seed([roster_seed, index].repeat(16), Algorithm::Ed25519);
            let mut rng =
                iroha_crypto::rng_from_seed_slice(&[b'T', b'C', b'R', roster_seed, index]);
            let hybrid = HybridKeyPair::generate(&mut rng).expect("auditor hybrid key");
            PrivateSettlementAuditorV1 {
                auditor_id: AccountId::new(signing.public_key().clone()),
                signing_key: signing.public_key().clone(),
                encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(hybrid.public()),
            }
        })
        .collect::<Vec<_>>();
    roster.sort_by(|left, right| left.auditor_id.cmp(&right.auditor_id));
    PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        dataspace_id: finalization_route_v1(0).dataspace_id,
        policy_id: Hash::new([b"torii class route policy".as_slice(), &[lineage]].concat()),
        revision: 1,
        key_epoch: 3,
        activation_height: 1,
        retirement_height: None,
        min_approvals: 1,
        capsule_padding: padding,
        auditors: roster,
    })
    .expect("class route policy")
}

/// The restricted governance of pool `pool` under `policy`.
fn class_governance(
    policy: &PrivateSettlementAuditPolicyV1,
    pool: u8,
) -> PrivateSettlementPoolGovernanceV1 {
    PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        finalization_route_v1(0),
        PrivacyPoolIdV1::new([pool; 32]),
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("bank-a", "regulated").expect("fixture domain"),
            "cbdc".parse().expect("fixture asset name"),
        ),
        [0x3A; 32],
        policy,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: 1,
            activation_height: 1,
            retirement_height: None,
        },
    )
    .expect("restricted pool governance")
}

/// One governed pool of the class chain and the policy its governance pins.
struct ClassPoolV1 {
    policy: PrivateSettlementAuditPolicyV1,
    installed: InstalledPrivateSettlementPoolV1,
}

/// The class chain: committed at the context height, with its pools.
struct ClassChainV1 {
    _chain: CertifiedTestChain,
    app: SharedAppState,
    height: u64,
    authority: PrivateSettlementCommitteeAuthorityV1,
    committee: Vec<KeyPair>,
    sponsor: KeyPair,
    /// `KiB16`, one auditor.
    kib16: ClassPoolV1,
    /// `KiB64`, one auditor.
    kib64: ClassPoolV1,
    /// `KiB4`, one auditor: the mask in force excludes the class.
    kib4: ClassPoolV1,
    /// `KiB64`, sixteen auditors: the envelope exceeds the governed byte cap.
    kib64_wide: ClassPoolV1,
}

fn class_chain() -> ClassChainV1 {
    let (authority, committee) = class_committee();
    let policies = [
        class_policy(0x16, KIB16, 1, 0x61),
        class_policy(0x64, KIB64, 1, 0x62),
        class_policy(0x04, KIB4, 1, 0x63),
        class_policy(0x65, KIB64, 16, 0x64),
    ];
    let governance = policies
        .iter()
        .zip([0xA1, 0xA2, 0xA3, 0xA4])
        .map(|(policy, pool)| class_governance(policy, pool))
        .collect::<Vec<_>>();
    let origin = [PrivacyCommitmentV1::new([0xD3; 32])];
    let outputs = class_outputs();
    let mut config = TestChainConfig::new(World::default(), 1);
    config.nexus = Some(iroha_config::parameters::actual::Nexus::default());
    // A policy update keeps the limits in force and schedules new ones; the signed initial
    // policy may schedule them for any later height, here the context height.
    config.genesis_parameters.push(Parameter::Custom(
        PrivateSettlementPolicyV1 {
            pending_update: Some(PrivateSettlementPolicyUpdateV1 {
                scheduled_at_height: 1,
                effective_at_height: CONTEXT_HEIGHT,
                next_limits: class_limits(),
            }),
            ..PrivateSettlementPolicyV1::protocol_default()
        }
        .to_custom_parameter()
        .expect("governed private-settlement policy schedule"),
    ));
    let installed = install_private_settlement_committee_and_pools_v1(
        &mut config,
        &authority,
        &governance
            .iter()
            .map(|restricted| (restricted, origin.as_slice(), outputs.as_slice()))
            .collect::<Vec<_>>(),
    );
    let mut chain =
        CertifiedTestChain::start(config).expect("signed genesis with committee, pools and policy");
    let mut time = 2;
    while u64::try_from(chain.state().view().height()).expect("height fits u64") < CONTEXT_HEIGHT {
        chain.commit_at(time, Vec::new());
        time += 1;
    }
    let height = u64::try_from(chain.state().view().height()).expect("height fits u64");
    assert_eq!(height, CONTEXT_HEIGHT);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let inner = Arc::get_mut(&mut app).expect("unique fixture app");
    inner.state = chain.state().clone();
    inner.kura = chain.kura().clone();
    assert_eq!(
        active_config_at_view(height, &app.state.view()).expect("committed limits"),
        class_limits()
    );
    let [kib16, kib64, kib4, kib64_wide] = policies;
    let [installed16, installed64, installed4, installed64_wide] =
        <[InstalledPrivateSettlementPoolV1; 4]>::try_from(installed).expect("four installed pools");
    ClassChainV1 {
        _chain: chain,
        app,
        height,
        authority,
        committee,
        sponsor: KeyPair::from_seed(vec![0xD5; 32], Algorithm::Ed25519),
        kib16: ClassPoolV1 {
            policy: kib16,
            installed: installed16,
        },
        kib64: ClassPoolV1 {
            policy: kib64,
            installed: installed64,
        },
        kib4: ClassPoolV1 {
            policy: kib4,
            installed: installed4,
        },
        kib64_wide: ClassPoolV1 {
            policy: kib64_wide,
            installed: installed64_wide,
        },
    }
}

/// Recompute every binding that depends on the capsule: the statement and delta capsule
/// digests, the statement and delta digests in the manifest, the payload digest and size.
fn rebind(material: &mut PrivateSettlementProvisionalLegMaterialV1) {
    let capsule_digest = material.audit_capsule.digest().expect("capsule digest");
    material.statement.audit_capsule_digest = capsule_digest;
    material.delta.capsule_digest = capsule_digest;
    material.delta.statement_digest = material.statement.digest().expect("statement digest");
    material.manifest.legs[0].delta_digest = material.delta.digest().expect("delta digest");
    let payload_digest = material.payload_digest().expect("payload digest");
    material.manifest.legs[0].payload_digest = payload_digest;
    material.availability_body.payload_digest = payload_digest;
    material.availability_body.payload_bytes = u32::try_from(
        material
            .sidecar_material_bytes_len()
            .expect("material size"),
    )
    .expect("material size fits u32");
}

/// Provisional material for leg 0 on `pool` under `policy`, bound to the class chain.
fn class_material(
    fixture: &ClassChainV1,
    policy: &PrivateSettlementAuditPolicyV1,
    pool: &InstalledPrivateSettlementPoolV1,
) -> PrivateSettlementProvisionalLegMaterialV1 {
    let sponsor = AccountId::new(fixture.sponsor.public_key().clone());
    let (mut manifest, _) = finalization_manifest_v1(&fixture.app.state.network_id, &sponsor);
    let route = fixture.authority.route;
    assert_eq!(manifest.legs[0].route, route);
    manifest.authority_context_height = CONTEXT_HEIGHT;
    manifest.expiry_height = EXPIRY_HEIGHT;
    manifest.legs[0].pool_id = pool.key.pool_id;
    manifest.legs[0].asset_binding_commitment = pool.governance.asset_binding_commitment;
    manifest.legs[0].audit_policy_digest = policy.policy_digest;
    for leg in &mut manifest.legs {
        leg.availability_certificate_digest = Hash::prehashed([0; Hash::LENGTH]);
    }
    manifest.bundle_id = manifest.computed_bundle_id().expect("bundle id");
    for index in 0..manifest.legs.len() {
        manifest.legs[index].delta_digest = finalization_delta_v1(&manifest, index)
            .digest()
            .expect("delta digest");
    }
    let mut delta = finalization_delta_v1(&manifest, 0);
    assert_eq!(delta.output_commitments, class_outputs());
    assert_eq!(delta.audit_key_epoch, policy.body.key_epoch);
    delta.old_epoch = pool.old_epoch;
    delta.old_root = pool.old_root;
    delta.new_epoch = pool.new_epoch;
    delta.new_root = pool.new_root;
    let padding = policy.body.capsule_padding;
    let audit_capsule = PrivateSettlementAuditCapsuleV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        aad: PrivateSettlementAuditAadV1 {
            network_id: manifest.network_id,
            bundle_id: manifest.bundle_id,
            leg_ordinal: 0,
            route,
            authority_digest: fixture.authority.digest().expect("authority digest"),
            authority_context_height: manifest.authority_context_height,
            audit_policy_digest: policy.policy_digest,
            audit_key_epoch: policy.body.key_epoch,
            plaintext_commitment: Hash::new(b"torii class route plaintext"),
        },
        padding,
        nonce: [0xE2; 24],
        ciphertext: vec![0xE3; padding.ciphertext_bytes()],
        wrapped_deks: policy
            .body
            .auditors
            .iter()
            .map(|auditor| PrivateSettlementWrappedDekV1 {
                auditor_id: auditor.auditor_id.clone(),
                ephemeral_x25519: [0xE4; 32],
                ml_kem_ciphertext: vec![0xE5; PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1],
                nonce: [0xE6; 24],
                wrapped_dek: vec![0xE7; PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1],
            })
            .collect(),
    };
    let profile = PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient;
    let statement = PrivateSettlementProofStatementV1 {
        account_funding: None,
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        profile,
        proof_profile_digest: profile.digest(),
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: 0,
        route,
        authority_context_height: manifest.authority_context_height,
        pool_id: delta.pool_id,
        asset_binding_commitment: delta.asset_binding_commitment,
        old_root: delta.old_root,
        new_root: delta.new_root,
        old_epoch: delta.old_epoch,
        new_epoch: delta.new_epoch,
        nullifiers: delta.nullifiers.clone(),
        output_commitments: delta.output_commitments.clone(),
        encrypted_outputs: delta.encrypted_outputs.clone(),
        audit_plaintext_commitment: audit_capsule.aad.plaintext_commitment,
        audit_input_commitment: [0xE8; 32],
        audit_capsule_digest: Hash::prehashed([0; Hash::LENGTH]),
        audit_policy_digest: policy.policy_digest,
        audit_key_epoch: policy.body.key_epoch,
        fee_intent_digest: manifest.fee_intent_digest,
        reimbursement_terms_commitment: manifest.reimbursement_terms_commitment,
        reimbursement_leg_ordinal: manifest.reimbursement_leg_ordinal,
        expiry_height: manifest.expiry_height,
    };
    let proof = b"torii class route opaque proof".to_vec();
    delta.proof_digest = iroha_data_model::nexus::private_settlement_proof_digest_v1(&proof);
    let availability_body = PrivateSettlementSidecarAvailabilityBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: manifest.network_id,
        bundle_id: manifest.bundle_id,
        leg_ordinal: 0,
        route,
        authority_digest: fixture.authority.digest().expect("authority digest"),
        authority_context_height: manifest.authority_context_height,
        payload_digest: Hash::prehashed([0; Hash::LENGTH]),
        payload_bytes: 1,
        retention_until_height: manifest.expiry_height + class_limits().sidecar_retention_blocks,
    };
    let mut material = PrivateSettlementProvisionalLegMaterialV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest,
        audit_policy: policy.clone(),
        committee_authority: fixture.authority.clone(),
        statement,
        proof,
        delta,
        audit_capsule,
        availability_body,
    };
    rebind(&mut material);
    material.validate().expect("class route material");
    material
}

/// `material` with its capsule labelled `class` and its ciphertext sized for that label.
fn relabelled(
    material: &PrivateSettlementProvisionalLegMaterialV1,
    class: PrivateSettlementCapsulePaddingV1,
) -> PrivateSettlementProvisionalLegMaterialV1 {
    let mut relabelled = material.clone();
    relabelled.audit_capsule.padding = class;
    relabelled.audit_capsule.ciphertext = vec![0xE3; class.ciphertext_bytes()];
    rebind(&mut relabelled);
    relabelled
}

/// `material` with its capsule labelled `class` while its ciphertext keeps the size of the
/// policy class.
fn falsely_relabelled(
    material: &PrivateSettlementProvisionalLegMaterialV1,
    class: PrivateSettlementCapsulePaddingV1,
) -> PrivateSettlementProvisionalLegMaterialV1 {
    let mut relabelled = material.clone();
    relabelled.audit_capsule.padding = class;
    rebind(&mut relabelled);
    relabelled
}

/// `material` with a changed capsule nonce and no binding recomputed.
fn stale_capsule_digest(
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> PrivateSettlementProvisionalLegMaterialV1 {
    let mut stale = material.clone();
    stale.audit_capsule.nonce[0] ^= 0x01;
    stale
}

/// The certified upload of `material`, its availability certificate aggregated by
/// `signers` (committee indices) under the bitmap of the first three members.
fn certified_upload_signed_by(
    fixture: &ClassChainV1,
    material: &PrivateSettlementProvisionalLegMaterialV1,
    signers: [usize; 3],
) -> PrivateSettlementLegUploadRequestV1 {
    let preimage = material
        .availability_body
        .signature_preimage()
        .expect("availability preimage");
    let signatures = signers
        .iter()
        .map(|&index| {
            Signature::try_new(fixture.committee[index].private_key(), &preimage)
                .expect("availability signature")
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let signature_refs = signatures.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let payload = material.payload_with_certificate(PrivateSettlementSidecarAvailabilityV1 {
        body: material.availability_body,
        signers_bitmap: 0b0111,
        aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
            .expect("availability aggregate"),
    });
    let mut manifest = material.manifest.clone();
    for (ordinal, leg) in (0_u8..).zip(&mut manifest.legs) {
        leg.availability_certificate_digest = if ordinal == 0 {
            payload.availability.digest().expect("availability digest")
        } else {
            Hash::new([ordinal, 0x55])
        };
    }
    PrivateSettlementLegUploadRequestV1 {
        manifest,
        audit_policy: material.audit_policy.clone(),
        committee_authority: material.committee_authority.clone(),
        payload,
    }
}

fn certified_upload(
    fixture: &ClassChainV1,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> PrivateSettlementLegUploadRequestV1 {
    certified_upload_signed_by(fixture, material, [0, 1, 2])
}

/// The restricted sidecar promotion builds from `request` at `height`.
fn sidecar_of(
    request: &PrivateSettlementLegUploadRequestV1,
    height: u64,
) -> PrivateSettlementRestrictedSidecarV1 {
    PrivateSettlementRestrictedSidecarV1 {
        manifest: request.manifest.clone(),
        policy: request.audit_policy.clone(),
        authority: request.committee_authority.clone(),
        payload: request.payload.clone(),
        stored_at_height: height,
    }
}

/// An empty file store holding at most `max_total_bytes`.
fn class_store(
    max_total_bytes: u64,
) -> (tempfile::TempDir, Arc<PrivateSettlementFileSidecarStoreV1>) {
    let directory = tempfile::tempdir().expect("temporary sidecar directory");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        directory.path().join("restricted-sidecars"),
        PrivateSettlementSidecarStoreConfigV1::new(4, max_total_bytes).expect("bounded store"),
    )
    .expect("open empty sidecar store");
    (directory, Arc::new(store))
}

/// The sorted entry names of the store directory.
fn store_files(directory: &tempfile::TempDir) -> Vec<String> {
    let mut names = std::fs::read_dir(directory.path().join("restricted-sidecars"))
        .expect("store directory")
        .map(|entry| {
            entry
                .expect("directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

/// A runtime whose availability signer is committee member 0.
fn class_runtime(
    fixture: &ClassChainV1,
    store: &Arc<PrivateSettlementFileSidecarStoreV1>,
) -> PrivateSettlementToriiRuntimeV1 {
    PrivateSettlementToriiRuntimeV1 {
        store: Some(Arc::clone(store)),
        availability_signer: Some(Arc::new(
            PrivateSettlementAvailabilitySignerV1::new(fixture.committee[0].clone())
                .expect("committee BLS availability signer"),
        )),
        phase_signer: None,
        admission: PrivateSettlementRequestAdmissionV1::new(
            &iroha_config::parameters::actual::NexusAtomicPrivateSettlement::default(),
        ),
    }
}

/// Send `body` to `handler` as the sponsor's authenticated request.
async fn call_as_sponsor(
    fixture: &ClassChainV1,
    runtime: &PrivateSettlementToriiRuntimeV1,
    handler: axum::routing::MethodRouter<SharedAppState>,
    body: Vec<u8>,
) -> Response {
    let sponsor = AccountId::new(fixture.sponsor.public_key().clone());
    let router = axum::Router::new()
        .route("/route", handler)
        .layer(Extension(runtime.clone()))
        .layer(Extension(VerifiedCanonicalRequest {
            account: sponsor,
            signer: fixture.sponsor.public_key().clone(),
            verified_signers: vec![fixture.sponsor.public_key().clone()],
            offchain_signing_key: false,
        }))
        .with_state(fixture.app.clone());
    let request = axum::http::Request::post("/route")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body))
        .expect("request");
    router.oneshot(request).await.expect("actual handler")
}

async fn share(
    fixture: &ClassChainV1,
    runtime: &PrivateSettlementToriiRuntimeV1,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> (StatusCode, String) {
    let request = PrivateSettlementAvailabilityShareRequestV1 {
        material: material.clone(),
    };
    refusal(
        call_as_sponsor(
            fixture,
            runtime,
            axum::routing::post(handler_availability_share),
            norito::json::to_vec(&request).expect("share request JSON"),
        )
        .await,
    )
    .await
}

async fn upload(
    fixture: &ClassChainV1,
    runtime: &PrivateSettlementToriiRuntimeV1,
    request: &PrivateSettlementLegUploadRequestV1,
) -> (StatusCode, String) {
    refusal(
        call_as_sponsor(
            fixture,
            runtime,
            axum::routing::post(handler_leg_upload),
            norito::json::to_vec(request).expect("upload request JSON"),
        )
        .await,
    )
    .await
}

/// The status and public code of a refusal; a success has no refusal envelope.
async fn refusal(response: Response) -> (StatusCode, String) {
    let status = response.status();
    assert!(
        !status.is_success(),
        "no class-route request here is accepted: {status}"
    );
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("bounded refusal");
    let code = crate::decode_error_envelope(&body, crate::ResponseFormat::Json)
        .expect("public refusal envelope")
        .code()
        .to_owned();
    (status, code)
}

fn invalid_request() -> (StatusCode, String) {
    (
        StatusCode::BAD_REQUEST,
        "private_settlement_invalid_request".to_owned(),
    )
}

/// Assert that `material` passes every gate the share route runs before the store precheck
/// on the current committed view: shape, Torii policy (mask, byte cap, committee authority)
/// and the committed-state entitlement.
fn assert_share_reaches_precheck(
    fixture: &ClassChainV1,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) {
    let view = fixture.app.state.view();
    assert!(share_material_shape_admissible_v1(material));
    validate_availability_share_policy(
        &fixture.app,
        &view,
        &PrivateSettlementAvailabilityShareRequestV1 {
            material: material.clone(),
        },
        fixture.height,
    )
    .expect("Torii share policy, mask and byte cap included");
    assert!(committee_authority_is_authoritative(
        &view,
        material.manifest.authority_context_height,
        &material.committee_authority
    ));
    recheck_private_settlement_provisional_upload_v1(&view, material)
        .expect("committed state entitles the upload");
}

#[tokio::test]
async fn share_route_refuses_a_capsule_class_other_than_the_governed_class() {
    let fixture = class_chain();
    let limits = class_limits();
    let twin = class_material(&fixture, &fixture.kib16.policy, &fixture.kib16.installed);
    let need = private_settlement_empty_store_admission_bytes_for_tests_v1(&twin, fixture.height);
    let (directory, short) = class_store(need - 1);
    let runtime = class_runtime(&fixture, &short);
    assert!(
        twin.committee_authority
            .validators
            .contains(&PeerId::from(fixture.committee[0].public_key().clone())),
        "the runtime's signer is a committee member"
    );

    // The correct-class twin passes every gate before the store precheck, and the store,
    // one byte short of the twin's need, refuses it there.
    assert_share_reaches_precheck(&fixture, &twin);
    let empty = store_files(&directory);
    assert_eq!(
        share(&fixture, &runtime, &twin).await,
        (
            StatusCode::INSUFFICIENT_STORAGE,
            "private_settlement_capacity_exceeded".to_owned()
        )
    );
    assert_eq!(
        admit_private_settlement_provisional_upload_v1(
            &fixture.app.state.view(),
            &short,
            twin.clone(),
            fixture.height,
        )
        .map(|_| ()),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded),
        "the twin's later site is the store's capacity precheck"
    );
    assert_eq!(store_files(&directory), empty);

    // The class-only negative: the twin relabelled to another permitted class, its
    // ciphertext sized for that class, the envelope within the cap and every dependent
    // binding recomputed. Only the class equality refuses it, at the shared validator.
    assert_eq!(
        relabelled(&twin, KIB16),
        twin,
        "the identity relabel is the twin"
    );
    let wrong = relabelled(&twin, KIB64);
    assert!(limits.permits_padding(KIB16) && limits.permits_padding(KIB64));
    assert!(audit_capsule_within_canonical_bound(
        &wrong.audit_capsule,
        limits.max_capsule_bytes
    ));
    assert_eq!(
        (
            &wrong.manifest.bundle_id,
            &wrong.audit_policy,
            &wrong.audit_capsule.aad
        ),
        (
            &twin.manifest.bundle_id,
            &twin.audit_policy,
            &twin.audit_capsule.aad
        )
    );
    assert_eq!(
        wrong.validate(),
        Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
    );
    assert!(!share_material_shape_admissible_v1(&wrong));
    assert_eq!(share(&fixture, &runtime, &wrong).await, invalid_request());
    assert_eq!(
        store_files(&directory),
        empty,
        "no record, share or custody"
    );
    assert_eq!(
        short
            .public_status(wrong.availability_body.payload_digest, fixture.height)
            .map(|_| ()),
        Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
    );

    // A correctly sized ciphertext falsely relabelled to another class meets the same
    // class equality before its size is checked.
    let false_label = falsely_relabelled(&twin, KIB64);
    assert_eq!(
        false_label.validate(),
        Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
    );
    assert_eq!(
        share(&fixture, &runtime, &false_label).await,
        invalid_request()
    );

    // A changed capsule with the correct class and stale bindings is a digest refusal.
    let stale = stale_capsule_digest(&twin);
    assert_eq!(
        stale.validate(),
        Err(PrivateSettlementValidationError::AuditCapsuleDigestMismatch)
    );
    assert_eq!(share(&fixture, &runtime, &stale).await, invalid_request());

    // A same-lineage substituted policy of another class, every digest recomputed, is
    // structurally valid and passes Torii policy, but committed governance refuses it.
    let substitute_policy = class_policy(0x16, KIB64, 1, 0x71);
    let original = &fixture.kib16.policy.body;
    assert_eq!(
        (
            substitute_policy.body.dataspace_id,
            substitute_policy.body.policy_id,
            substitute_policy.body.revision,
            substitute_policy.body.key_epoch
        ),
        (
            original.dataspace_id,
            original.policy_id,
            original.revision,
            original.key_epoch
        )
    );
    assert_ne!(
        substitute_policy.policy_digest,
        fixture.kib16.policy.policy_digest
    );
    let substitute = class_material(&fixture, &substitute_policy, &fixture.kib16.installed);
    {
        let view = fixture.app.state.view();
        validate_availability_share_policy(
            &fixture.app,
            &view,
            &PrivateSettlementAvailabilityShareRequestV1 {
                material: substitute.clone(),
            },
            fixture.height,
        )
        .expect("the substitute passes Torii policy");
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(&view, &substitute),
            Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
        );
    }
    assert_eq!(
        share(&fixture, &runtime, &substitute).await,
        (
            StatusCode::FORBIDDEN,
            "private_settlement_upload_not_admissible".to_owned()
        )
    );

    // An oversized complete envelope with the correct, permitted class is refused at the
    // Torii byte cap; its one-auditor twin of the same class reaches the store precheck.
    let wide = class_material(
        &fixture,
        &fixture.kib64_wide.policy,
        &fixture.kib64_wide.installed,
    );
    let narrow = class_material(&fixture, &fixture.kib64.policy, &fixture.kib64.installed);
    assert_eq!(wide.validate(), Ok(()));
    assert!(limits.permits_padding(wide.audit_capsule.padding));
    assert!(!audit_capsule_within_canonical_bound(
        &wide.audit_capsule,
        limits.max_capsule_bytes
    ));
    assert!(audit_capsule_within_canonical_bound(
        &narrow.audit_capsule,
        limits.max_capsule_bytes
    ));
    assert_eq!(share(&fixture, &runtime, &wide).await, invalid_request());
    assert_share_reaches_precheck(&fixture, &narrow);
    let (narrow_directory, narrow_short) = class_store(
        private_settlement_empty_store_admission_bytes_for_tests_v1(&narrow, fixture.height) - 1,
    );
    let narrow_empty = store_files(&narrow_directory);
    assert_eq!(
        share(&fixture, &class_runtime(&fixture, &narrow_short), &narrow).await,
        (
            StatusCode::INSUFFICIENT_STORAGE,
            "private_settlement_capacity_exceeded".to_owned()
        )
    );
    assert_eq!(store_files(&narrow_directory), narrow_empty);

    // A correct-class request whose class the mask in force excludes is refused by the
    // Torii mask check; the permitted twin above reaches the precheck.
    let excluded = class_material(&fixture, &fixture.kib4.policy, &fixture.kib4.installed);
    assert_eq!(excluded.validate(), Ok(()));
    assert!(!limits.permits_padding(KIB4));
    assert!(audit_capsule_within_canonical_bound(
        &excluded.audit_capsule,
        limits.max_capsule_bytes
    ));
    assert_eq!(
        share(&fixture, &runtime, &excluded).await,
        invalid_request()
    );
    assert_eq!(store_files(&directory), empty);
    // Behind the Torii mask check, committed-state entitlement refuses the same material on its
    // own: fresh admission stops before the store precheck, whose short capacity would admit
    // this smaller record, and before the proof. The permitted twin's entitlement holds.
    {
        let view = fixture.app.state.view();
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(&view, &excluded),
            Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
        );
        assert_eq!(
            admit_private_settlement_provisional_upload_v1(
                &view,
                &short,
                excluded.clone(),
                fixture.height,
            )
            .map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
            "the entitlement refuses before the precheck and the proof"
        );
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(&view, &twin),
            Ok(())
        );
    }
    assert_eq!(store_files(&directory), empty);

    // No refusal above left a reservation or a sponsor charge: on a store sized exactly to
    // the twin's need, after the wrong-class request, the twin is granted the precheck and
    // meets the native verifier, which refuses its opaque proof.
    let (exact_directory, exact) = class_store(need);
    let exact_runtime = class_runtime(&fixture, &exact);
    let exact_empty = store_files(&exact_directory);
    assert_eq!(
        share(&fixture, &exact_runtime, &wrong).await,
        invalid_request()
    );
    assert_eq!(
        admit_private_settlement_provisional_upload_v1(
            &fixture.app.state.view(),
            &exact,
            twin.clone(),
            fixture.height,
        )
        .map(|_| ()),
        Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar),
        "the precheck grants the twin; only its opaque proof is refused"
    );
    assert_eq!(store_files(&exact_directory), exact_empty);
}

#[tokio::test]
async fn upload_route_refuses_a_capsule_class_other_than_the_governed_class() {
    let fixture = class_chain();
    let limits = class_limits();
    let material = class_material(&fixture, &fixture.kib16.policy, &fixture.kib16.installed);
    let twin = certified_upload(&fixture, &material);
    let (directory, store) = class_store(64 * 1024 * 1024);
    let runtime = class_runtime(&fixture, &store);
    let empty = store_files(&directory);
    let policy_passes = |request: &PrivateSettlementLegUploadRequestV1| {
        validate_upload_policy(
            &fixture.app,
            &fixture.app.state.view(),
            request,
            fixture.height,
        )
        .is_ok()
    };

    // The correct-class twin passes Torii policy (mask, byte cap, committee authority) and
    // the sidecar validation promotion runs first, and promotion then finds no provisional
    // copy on this healthy store.
    assert!(policy_passes(&twin));
    sidecar_of(&twin, fixture.height)
        .validate()
        .expect("the twin's sidecar and certificate validate");
    assert_eq!(
        upload(&fixture, &runtime, &twin).await,
        (
            StatusCode::NOT_FOUND,
            "private_settlement_unavailable".to_owned()
        )
    );
    assert_eq!(
        store.promote(sidecar_of(&twin, fixture.height)),
        Err(PrivateSettlementSidecarStoreErrorV1::Unavailable),
        "the twin's later site is the provisional lookup"
    );
    assert_eq!(store_files(&directory), empty);

    // The class-only negative: relabelled to another permitted class with its ciphertext
    // sized for it, inside the cap, every binding recomputed and the certificate re-signed.
    assert_eq!(
        certified_upload(&fixture, &relabelled(&material, KIB16)),
        twin,
        "the identity relabel is the twin"
    );
    let wrong = certified_upload(&fixture, &relabelled(&material, KIB64));
    assert!(policy_passes(&wrong), "mask and byte cap admit the label");
    assert_eq!(
        wrong
            .payload
            .validate_against(&wrong.manifest, &wrong.audit_policy),
        Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
    );
    assert_eq!(
        sidecar_of(&wrong, fixture.height).validate(),
        Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
    );
    assert_eq!(upload(&fixture, &runtime, &wrong).await, invalid_request());
    assert_eq!(store_files(&directory), empty, "no promotion or custody");
    assert_eq!(
        store
            .public_status(
                wrong.payload.availability.body.payload_digest,
                fixture.height
            )
            .map(|_| ()),
        Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
    );

    // Falsely relabelled, correctly sized ciphertext: the same class equality.
    let false_label = certified_upload(&fixture, &falsely_relabelled(&material, KIB64));
    assert!(policy_passes(&false_label));
    assert_eq!(
        false_label
            .payload
            .validate_against(&false_label.manifest, &false_label.audit_policy),
        Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
    );
    assert_eq!(
        upload(&fixture, &runtime, &false_label).await,
        invalid_request()
    );

    // Correct class, changed capsule with stale bindings: a digest refusal.
    let mut stale = twin.clone();
    stale.payload.audit_capsule.nonce[0] ^= 0x01;
    assert!(policy_passes(&stale));
    assert_eq!(
        stale
            .payload
            .validate_against(&stale.manifest, &stale.audit_policy),
        Err(PrivateSettlementValidationError::AuditCapsuleDigestMismatch)
    );
    assert_eq!(upload(&fixture, &runtime, &stale).await, invalid_request());

    // Correct class, bad availability signature: the payload validates and only the
    // certificate refuses it.
    let unsigned = certified_upload_signed_by(&fixture, &material, [0, 1, 3]);
    assert!(policy_passes(&unsigned));
    assert_eq!(
        unsigned
            .payload
            .validate_against(&unsigned.manifest, &unsigned.audit_policy),
        Ok(())
    );
    assert_eq!(
        sidecar_of(&unsigned, fixture.height).validate(),
        Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
    );
    assert_eq!(
        upload(&fixture, &runtime, &unsigned).await,
        invalid_request()
    );

    // An oversized complete envelope of the correct, permitted class: the Torii byte cap.
    let wide = certified_upload(
        &fixture,
        &class_material(
            &fixture,
            &fixture.kib64_wide.policy,
            &fixture.kib64_wide.installed,
        ),
    );
    assert_eq!(
        wide.payload
            .validate_against(&wide.manifest, &wide.audit_policy),
        Ok(())
    );
    assert!(limits.permits_padding(wide.payload.audit_capsule.padding));
    assert!(!policy_passes(&wide));
    assert_eq!(upload(&fixture, &runtime, &wide).await, invalid_request());

    // A correct-class upload whose class the mask excludes: the Torii mask check.
    let excluded_material = class_material(&fixture, &fixture.kib4.policy, &fixture.kib4.installed);
    let excluded = certified_upload(&fixture, &excluded_material);
    assert_eq!(
        excluded
            .payload
            .validate_against(&excluded.manifest, &excluded.audit_policy),
        Ok(())
    );
    assert!(!limits.permits_padding(KIB4));
    assert!(audit_capsule_within_canonical_bound(
        &excluded.payload.audit_capsule,
        limits.max_capsule_bytes
    ));
    assert!(!policy_passes(&excluded));
    assert_eq!(
        upload(&fixture, &runtime, &excluded).await,
        invalid_request()
    );
    assert_eq!(store_files(&directory), empty);
    // Behind the Torii mask check, committed-state entitlement refuses the same material on its
    // own, and the permitted twin's entitlement holds at the same view.
    let view = fixture.app.state.view();
    assert_eq!(
        recheck_private_settlement_provisional_upload_v1(&view, &excluded_material),
        Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
    );
    assert_eq!(
        recheck_private_settlement_provisional_upload_v1(&view, &material),
        Ok(())
    );
}
