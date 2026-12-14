//! The audit capsule padding class of fresh custody against the network mask in force.
//!
//! Baseline pool governance commits only the digest of its audit policy. The governed
//! successor also publishes its class at every revision. Committed-state entitlement
//! judges the class of the policy that digest authenticates against the mask in force at the
//! view it reads: at fresh admission, and again at the pre-write recheck over a fresh view.
//! Pools here are activated and rotated through the native governance instruction handlers at
//! real block heights, and the mask changes only through the governed private-settlement
//! policy parameter, at block start. Each case runs on a chain whose mask excludes a class and
//! on a twin chain that differs only in its mask.
//!
//! Material is built here with a capsule that matches its authenticated policy, every binding
//! recomputed, and a capsule size within the byte ceiling in force. Fixture proofs are opaque,
//! so the verification step is a counted stand-in that accepts.

use super::{admit_provisional_upload_with_v1, recheck_private_settlement_provisional_upload_v1};
use crate::{
    kura::Kura,
    private_settlement::{
        availability::{
            PrivateSettlementAvailabilityErrorV1, PrivateSettlementAvailabilitySignerV1,
        },
        global_state::PrivateSettlementPoolKeyExtV1 as _,
        sidecar_store::{
            PrivateSettlementFileSidecarStoreV1, PrivateSettlementSidecarStoreConfigV1,
            PrivateSettlementSidecarStoreErrorV1, PrivateSettlementSidecarStoreOutcomeV1,
            PrivateSettlementVerifiedProvisionalUploadV1,
            private_settlement_empty_store_admission_bytes_for_tests_v1,
        },
        state::{PrivateSettlementPoolGovernanceExtV1 as _, PrivateSettlementPoolStateExtV1 as _},
    },
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{State, StorageReadOnly as _},
    sumeragi::test_chain::install_private_settlement_committee_lane_v1,
};
use iroha_crypto::{Algorithm, Hash, HashOf, HybridKeyPair, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    asset::AssetDefinitionId,
    block::{BlockHeader, consensus::SumeragiRootScope},
    isi::private_settlement::{
        ActivatePrivateSettlementPoolV1, RotatePrivateSettlementPoolPolicyV1,
    },
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1,
        PRIVATE_SETTLEMENT_WRAPPED_DEK_BYTES_V1, PrivateSettlementAuditAadV1,
        PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPolicyBodyV1,
        PrivateSettlementAuditPolicyV1, PrivateSettlementAuditorV1,
        PrivateSettlementCapsulePaddingV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementHybridPublicKeyV1, PrivateSettlementPoolGovernanceLifecycleV1,
        PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolGovernanceV1,
        PrivateSettlementPoolKeyV1, PrivateSettlementProofProfileV1,
        PrivateSettlementProofStatementV1, PrivateSettlementProvisionalLegMaterialV1,
        PrivateSettlementSidecarAvailabilityBodyV1, PrivateSettlementWrappedDekV1,
        private_settlement_capsule_canonical_upper_bound_v1,
    },
    parameter::Parameter,
    permission::Permission,
    privacy::{
        PrivacyCommitmentV1, PrivacyPoolIdV1, PrivateSettlementPolicyUpdateV1,
        PrivateSettlementPolicyV1, PrivateSettlementValidityLimitsV1,
    },
};
use iroha_executor_data_model::permission::governance::CanEnactGovernance;
use iroha_model_base::{chain::ChainId, domain::DomainId, peer::PeerId};
use iroha_test_samples::{
    ALICE_ID,
    private_settlement::{finalization_delta_v1, finalization_manifest_v1, finalization_route_v1},
};
use std::{cell::Cell, num::NonZeroU64};

const KIB4: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB4;
const KIB16: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB16;
const KIB64: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB64;
const KIB256: PrivateSettlementCapsulePaddingV1 = PrivateSettlementCapsulePaddingV1::KiB256;
const EVERY_CLASS: [PrivateSettlementCapsulePaddingV1; 4] = [KIB4, KIB16, KIB64, KIB256];
/// The one pool every case governs, on leg 0's route.
const POOL: [u8; 32] = [0x5A; 32];
const EXPIRY_HEIGHT: u64 = 100;

/// The protocol default limits with a mask permitting exactly `classes`.
fn limits(classes: &[PrivateSettlementCapsulePaddingV1]) -> PrivateSettlementValidityLimitsV1 {
    let mut limits = PrivateSettlementValidityLimitsV1::protocol_default();
    limits.capsule_padding_classes = 0;
    for bit in 0..4_u8 {
        let mut single = limits;
        single.capsule_padding_classes = 1 << bit;
        if classes.iter().any(|class| single.permits_padding(*class)) {
            limits.capsule_padding_classes |= 1 << bit;
        }
    }
    for class in EVERY_CLASS {
        assert_eq!(limits.permits_padding(class), classes.contains(&class));
    }
    limits
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"private-settlement padding mask network",
    )))
}

fn pool_key() -> PrivateSettlementPoolKeyV1 {
    PrivateSettlementPoolKeyV1::new(finalization_route_v1(0), PrivacyPoolIdV1::new(POOL))
        .expect("fixture pool key")
}

/// Leg 0's output commitments in [`finalization_delta_v1`].
fn outputs() -> Vec<PrivacyCommitmentV1> {
    (0_u8..3)
        .map(|slot| PrivacyCommitmentV1::new([0x20 + slot; 32]))
        .collect()
}

/// Four BLS committee keys in ascending peer order, and their authority on leg 0's route.
fn committee() -> (PrivateSettlementCommitteeAuthorityV1, Vec<KeyPair>) {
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

/// Revision `revision` of the pool's audit policy, with key epoch `revision + 2` and class
/// `padding`: one lineage (data space and policy id) for every revision.
fn audit_policy(
    revision: u8,
    padding: PrivateSettlementCapsulePaddingV1,
) -> PrivateSettlementAuditPolicyV1 {
    let signing = KeyPair::from_seed(vec![0xA0 + revision; 32], Algorithm::Ed25519);
    let mut rng = iroha_crypto::rng_from_seed_slice(&[b'P', b'M', revision]);
    let hybrid = HybridKeyPair::generate(&mut rng).expect("auditor hybrid key");
    PrivateSettlementAuditPolicyV1::new(PrivateSettlementAuditPolicyBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        dataspace_id: finalization_route_v1(0).dataspace_id,
        policy_id: Hash::new(b"padding mask pool audit policy"),
        revision: revision.into(),
        key_epoch: u64::from(revision) + 2,
        activation_height: 1,
        retirement_height: None,
        min_approvals: 1,
        capsule_padding: padding,
        auditors: vec![PrivateSettlementAuditorV1 {
            auditor_id: AccountId::new(signing.public_key().clone()),
            signing_key: signing.public_key().clone(),
            encryption_key: PrivateSettlementHybridPublicKeyV1::from_hybrid(hybrid.public()),
        }],
    })
    .expect("pool audit policy")
}

/// The restricted governance record of the pool's revision `revision` under `policy`,
/// activated at `activation_height`.
fn restricted_governance(
    policy: &PrivateSettlementAuditPolicyV1,
    revision: u64,
    activation_height: u64,
) -> PrivateSettlementPoolGovernanceV1 {
    PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        finalization_route_v1(0),
        PrivacyPoolIdV1::new(POOL),
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("bank-a", "regulated").expect("fixture domain"),
            "cbdc".parse().expect("fixture asset name"),
        ),
        [0x3A; 32],
        policy,
        PrivateSettlementPoolGovernanceLifecycleV1 {
            governance_revision: revision,
            activation_height,
            retirement_height: None,
        },
    )
    .expect("restricted pool governance")
}

/// The activation instruction of `record`: it carries only the public projection, so the
/// handler sees the policy digest and never the policy or its class.
fn activation(record: &PrivateSettlementPoolGovernanceV1) -> ActivatePrivateSettlementPoolV1 {
    let body = &record.body;
    ActivatePrivateSettlementPoolV1 {
        version: body.version,
        route: body.route,
        pool_id: body.pool_id,
        asset_binding_commitment: body.asset_binding_commitment,
        audit_policy_digest: body.audit_policy_digest,
        audit_key_epoch: body.audit_key_epoch,
        lifecycle: body.lifecycle,
        governance_digest: record.governance_digest,
        initial_commitments: vec![PrivacyCommitmentV1::new([0xD3; 32])],
    }
}

/// The rotation instruction from `current` to `replacement`, digest only as for activation.
fn rotation(
    current: &PrivateSettlementPoolGovernanceV1,
    replacement: &PrivateSettlementPoolGovernanceV1,
) -> RotatePrivateSettlementPoolPolicyV1 {
    let body = &replacement.body;
    RotatePrivateSettlementPoolPolicyV1 {
        version: body.version,
        route: body.route,
        pool_id: body.pool_id,
        expected_governance_digest: current.governance_digest,
        asset_binding_commitment: body.asset_binding_commitment,
        audit_policy_digest: body.audit_policy_digest,
        audit_key_epoch: body.audit_key_epoch,
        lifecycle: body.lifecycle,
        governance_digest: replacement.governance_digest,
    }
}

fn header(height: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).expect("nonzero block height"),
        None,
        None,
        height * 1_000,
        0,
    )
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

/// An empty file store sized exactly to `material` stored at `height`, and its directory.
fn exact_store(
    material: &PrivateSettlementProvisionalLegMaterialV1,
    height: u64,
) -> (tempfile::TempDir, PrivateSettlementFileSidecarStoreV1) {
    let directory = tempfile::tempdir().expect("temporary sidecar directory");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        directory.path().join("restricted-sidecars"),
        PrivateSettlementSidecarStoreConfigV1::new(
            4,
            private_settlement_empty_store_admission_bytes_for_tests_v1(material, height),
        )
        .expect("bounded store"),
    )
    .expect("open empty sidecar store");
    (directory, store)
}

/// The sorted entry names of the store directory.
fn records(directory: &tempfile::TempDir) -> Vec<String> {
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

/// One node's committed State with the private-settlement committee lane of leg 0's route.
struct MaskChainV1 {
    state: State,
    authority: PrivateSettlementCommitteeAuthorityV1,
    committee: Vec<KeyPair>,
    /// The height of the latest committed block.
    height: Cell<u64>,
}

impl MaskChainV1 {
    /// A State whose committed World holds the committee lane and `policy` as the governed
    /// private-settlement policy.
    fn new(policy: PrivateSettlementPolicyV1) -> Self {
        let (authority, committee) = committee();
        let mut world =
            crate::sumeragi::lanes::routing::test_support::world(SumeragiRootScope::Global);
        install_private_settlement_committee_lane_v1(&mut world, &authority);
        world
            .set_parameter_for_testing(Parameter::Custom(
                policy
                    .to_custom_parameter()
                    .expect("private-settlement policy parameter"),
            ))
            .expect("the governed private-settlement policy");
        let state = State::new_with_chain_and_network_id_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("private-settlement-padding-mask"),
            network(),
        );
        Self {
            state,
            authority,
            committee,
            height: Cell::new(0),
        }
    }

    /// Execute `instruction` as the governance authority in a block at `height` and commit
    /// the block's World.
    fn govern(&self, height: u64, instruction: impl Execute) {
        assert!(height > self.height.get());
        let mut block = self.state.block(header(height));
        let mut transaction = block.transaction();
        transaction
            .world
            .add_account_permission(&ALICE_ID, Permission::from(CanEnactGovernance));
        instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect("the governance handler installs the revision");
        transaction.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("commit the block's World");
        self.height.set(height);
    }

    /// Start and commit a block at `height` with no transaction; block start brings a mask
    /// scheduled for `height` into force.
    fn advance(&self, height: u64) {
        assert!(height > self.height.get());
        self.state
            .block(header(height))
            .commit_world_overlay_for_testing()
            .expect("commit the block's World");
        self.height.set(height);
    }

    /// The limits in force at the committed view.
    fn limits_in_force(&self) -> PrivateSettlementValidityLimitsV1 {
        PrivateSettlementPolicyV1::from_parameters(self.state.view().world().parameters.get())
            .expect("committed private-settlement policy")
            .current_limits
    }

    /// The pool's committed governance projection.
    fn governance(&self) -> PrivateSettlementPoolGovernanceProjectionV1 {
        self.state
            .view()
            .world()
            .private_settlement_governance
            .get(&pool_key())
            .expect("governed pool")
            .clone()
    }

    /// Provisional material for leg 0 on the pool under `policy` at `context_height`,
    /// extending the committed head with the successor committed state derives.
    fn material(
        &self,
        policy: &PrivateSettlementAuditPolicyV1,
        context_height: u64,
    ) -> PrivateSettlementProvisionalLegMaterialV1 {
        let governance = self.governance();
        let pool = self
            .state
            .view()
            .world()
            .private_settlement_pools
            .get(&pool_key())
            .expect("pool frontier")
            .clone();
        let successor = pool.successor(&outputs()).expect("successor frontier");
        let sponsor = AccountId::new(
            KeyPair::from_seed(vec![0xD5; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let (mut manifest, _) = finalization_manifest_v1(&network(), &sponsor);
        let route = self.authority.route;
        assert_eq!(manifest.legs[0].route, route);
        manifest.authority_context_height = context_height;
        manifest.expiry_height = EXPIRY_HEIGHT;
        manifest.legs[0].pool_id = PrivacyPoolIdV1::new(POOL);
        manifest.legs[0].asset_binding_commitment = governance.asset_binding_commitment;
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
        assert_eq!(delta.output_commitments, outputs());
        delta.audit_key_epoch = policy.body.key_epoch;
        delta.old_epoch = pool.epoch();
        delta.old_root = pool.root();
        delta.new_epoch = successor.epoch;
        delta.new_root = successor.root;
        let padding = policy.body.capsule_padding;
        let authority_digest = self.authority.digest().expect("authority digest");
        let audit_capsule = PrivateSettlementAuditCapsuleV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            aad: PrivateSettlementAuditAadV1 {
                network_id: manifest.network_id,
                bundle_id: manifest.bundle_id,
                leg_ordinal: 0,
                route,
                authority_digest,
                authority_context_height: manifest.authority_context_height,
                audit_policy_digest: policy.policy_digest,
                audit_key_epoch: policy.body.key_epoch,
                plaintext_commitment: Hash::new(b"padding mask plaintext"),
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
                    ml_kem_ciphertext: vec![
                        0xE5;
                        PRIVATE_SETTLEMENT_ML_KEM_768_CIPHERTEXT_BYTES_V1
                    ],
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
        let proof = b"padding mask opaque proof".to_vec();
        delta.proof_digest = iroha_data_model::nexus::private_settlement_proof_digest_v1(&proof);
        let availability_body = PrivateSettlementSidecarAvailabilityBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: manifest.network_id,
            bundle_id: manifest.bundle_id,
            leg_ordinal: 0,
            route,
            authority_digest,
            authority_context_height: manifest.authority_context_height,
            payload_digest: Hash::prehashed([0; Hash::LENGTH]),
            payload_bytes: 1,
            retention_until_height: EXPIRY_HEIGHT
                + PrivateSettlementValidityLimitsV1::protocol_default().sidecar_retention_blocks,
        };
        let mut material = PrivateSettlementProvisionalLegMaterialV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest,
            audit_policy: policy.clone(),
            committee_authority: self.authority.clone(),
            statement,
            proof,
            delta,
            audit_capsule,
            availability_body,
        };
        rebind(&mut material);
        material
            .validate()
            .expect("a capsule matching its authenticated policy");
        // The byte ceiling in force admits the capsule.
        assert!(
            private_settlement_capsule_canonical_upper_bound_v1(
                u64::try_from(padding.plaintext_bytes()).expect("class bytes fit u64"),
                1,
            ) <= self.limits_in_force().max_capsule_bytes
        );
        material
    }

    /// Admission at the committed view with stand-ins for the store precheck and the
    /// verifier, counting each: `(result, prechecks, verifications)`.
    fn admit_counting(
        &self,
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> (
        Result<(), PrivateSettlementSidecarStoreErrorV1>,
        usize,
        usize,
    ) {
        let prechecks = Cell::new(0_usize);
        let verifications = Cell::new(0_usize);
        let view = self.state.view();
        let result = admit_provisional_upload_with_v1(
            view.world(),
            material,
            || {
                prechecks.set(prechecks.get() + 1);
                Ok(())
            },
            || {
                verifications.set(verifications.get() + 1);
                Ok(())
            },
        );
        (result, prechecks.get(), verifications.get())
    }

    /// Admission at the committed view with `store`'s real precheck, which reserves capacity
    /// and the sponsor's quota for the upload, and an accepting verifier stand-in.
    fn admit_into<'store>(
        &self,
        store: &'store PrivateSettlementFileSidecarStoreV1,
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> Result<
        PrivateSettlementVerifiedProvisionalUploadV1<'store>,
        PrivateSettlementSidecarStoreErrorV1,
    > {
        let height = self.height.get();
        let view = self.state.view();
        admit_provisional_upload_with_v1(
            view.world(),
            material,
            || store.precheck_provisional_admission_v1(material, height),
            || Ok(()),
        )
        .map(|admission| {
            PrivateSettlementVerifiedProvisionalUploadV1::assume_verified_for_store_tests(
                admission,
                material.clone(),
                height,
            )
        })
    }

    /// The pre-write recheck over a fresh committed view, as the node runs it.
    fn recheck(
        &self,
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        recheck_private_settlement_provisional_upload_v1(&self.state.view(), material)
    }

    /// A committee member's availability signer.
    fn signer(&self) -> PrivateSettlementAvailabilitySignerV1 {
        PrivateSettlementAvailabilitySignerV1::new(self.committee[0].clone())
            .expect("committee availability signer")
    }
}

/// A fresh upload admitted, rechecked over a fresh view, stored and signed.
fn assert_stored_and_signed(
    chain: &MaskChainV1,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) {
    let (directory, store) = exact_store(material, chain.height.get());
    let empty = records(&directory);
    let upload = chain.admit_into(&store, material).expect("fresh admission");
    let signer = chain.signer();
    let (outcome, share) = signer
        .persist_and_sign(upload, |candidate| chain.recheck(candidate))
        .expect("stored and signed");
    assert_eq!(outcome, PrivateSettlementSidecarStoreOutcomeV1::Stored);
    assert_eq!(share.body, material.availability_body);
    assert_eq!(&share.signer, signer.peer_id());
    assert_ne!(records(&directory), empty, "the record is durable");
}

/// An upload admitted while the mask in force permits its policy's class is refused at the
/// pre-write recheck once a block brings into force a mask that excludes the class, because
/// the recheck reads a fresh committed view: nothing is written or signed, the admission's
/// reservation is released with no sponsor charge, and fresh admission at that view is refused
/// before the store precheck and the proof. On the twin chain the scheduled mask keeps the
/// class, and the same upload is stored and signed.
#[test]
fn a_mask_excluding_the_class_after_admission_refuses_the_write_and_the_share() {
    let policy = audit_policy(1, KIB16);
    let record = restricted_governance(&policy, 1, 2);
    for (label, next_classes, refused) in [
        ("excluding", &[KIB4, KIB64, KIB256][..], true),
        ("twin", &[KIB16, KIB64, KIB256][..], false),
    ] {
        let chain = MaskChainV1::new(PrivateSettlementPolicyV1 {
            current_limits: limits(&EVERY_CLASS),
            pending_update: Some(PrivateSettlementPolicyUpdateV1 {
                scheduled_at_height: 1,
                effective_at_height: 3,
                next_limits: limits(next_classes),
            }),
            ..PrivateSettlementPolicyV1::protocol_default()
        });
        chain.govern(2, activation(&record));
        let material = chain.material(&policy, 2);
        assert!(chain.limits_in_force().permits_padding(KIB16), "{label}");
        let (directory, store) = exact_store(&material, 2);
        let empty = records(&directory);
        let upload = chain
            .admit_into(&store, &material)
            .expect("admitted while the mask in force permits the class");

        // Block 3 starts and brings the scheduled mask into force.
        chain.advance(3);
        assert_eq!(chain.limits_in_force(), limits(next_classes), "{label}");
        let signer = chain.signer();
        let written = signer.persist_and_sign(upload, |candidate| chain.recheck(candidate));
        if refused {
            assert_eq!(
                written.map(|_| ()),
                Err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused(
                    PrivateSettlementSidecarStoreErrorV1::NotAdmissible
                )),
                "the typed inner cause; no share"
            );
            assert_eq!(records(&directory), empty, "no durable custody write");
            // The store is sized exactly to this upload: it grants the same precheck again,
            // so the refusal released the reservation and charged the sponsor nothing.
            store
                .precheck_provisional_admission_v1(&material, 2)
                .map(|_| ())
                .expect("the refused upload holds no reservation or charge");
            assert_eq!(
                chain.admit_counting(&material),
                (
                    Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                    0,
                    0
                ),
                "fresh admission at the excluding view"
            );
        } else {
            let (outcome, share) = written.expect("the twin is stored and signed");
            assert_eq!(outcome, PrivateSettlementSidecarStoreOutcomeV1::Stored);
            assert_eq!(share.body, material.availability_body);
            assert_eq!(&share.signer, signer.peer_id());
            assert_ne!(records(&directory), empty);
        }
    }
}

/// Pool governance commits only the audit policy digest, so activation and rotation install a
/// revision whose policy class the mask in force excludes, and fresh admission under it is
/// refused before the store precheck and the proof. Rotating out to a permitted class restores
/// fresh admission, the write and the share on the same pool. The twin chain differs only in a
/// mask permitting every class and admits every revision. After each rotation the prior
/// revision's authentic policy stays bound to the heights it governed, the binding historical
/// audit reads use, and entitles no fresh custody on either chain.
#[test]
fn activation_and_rotation_into_an_excluded_class_install_and_rotation_out_admits_again() {
    let revisions = [
        audit_policy(1, KIB4),
        audit_policy(2, KIB256),
        audit_policy(3, KIB16),
    ];
    let records_of = revisions
        .iter()
        .zip(1_u64..)
        .map(|(policy, revision)| restricted_governance(policy, revision, revision + 1))
        .collect::<Vec<_>>();
    let refused = (
        Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
        0,
        0,
    );
    for (label, classes) in [
        ("excluding", &[KIB16, KIB64][..]),
        ("twin", &EVERY_CLASS[..]),
    ] {
        let chain = MaskChainV1::new(PrivateSettlementPolicyV1 {
            current_limits: limits(classes),
            ..PrivateSettlementPolicyV1::protocol_default()
        });
        let in_force = chain.limits_in_force();
        assert_eq!(in_force, limits(classes));
        assert_eq!(
            [KIB4, KIB256, KIB16].map(|class| in_force.permits_padding(class)),
            if label == "excluding" {
                [false, false, true]
            } else {
                [true, true, true]
            }
        );
        for (index, (policy, record)) in revisions.iter().zip(&records_of).enumerate() {
            let height = record.body.lifecycle.activation_height;
            if index == 0 {
                chain.govern(height, activation(record));
            } else {
                chain.govern(height, rotation(&records_of[index - 1], record));
            }
            let installed = chain.governance();
            assert_eq!(
                (
                    installed.audit_policy_digest,
                    installed.audit_key_epoch,
                    installed.lifecycle
                ),
                (
                    policy.policy_digest,
                    policy.body.key_epoch,
                    record.body.lifecycle
                ),
                "{label}: revision {} installed",
                index + 1
            );
            let material = chain.material(policy, height);
            let expected = if in_force.permits_padding(policy.body.capsule_padding) {
                (Ok(()), 1, 1)
            } else {
                refused.clone()
            };
            assert_eq!(
                chain.admit_counting(&material),
                expected,
                "{label}: fresh admission under revision {}",
                index + 1
            );
            assert_eq!(chain.recheck(&material), expected.0);
            if index > 0 {
                let prior = &revisions[index - 1];
                let prior_height = records_of[index - 1].body.lifecycle.activation_height;
                assert_eq!(
                    installed
                        .policy_revision_at(prior, prior_height)
                        .map(|revision| revision.audit_policy_digest),
                    Ok(prior.policy_digest),
                    "{label}: the prior revision governs its own heights"
                );
                for context in [prior_height, height] {
                    assert_eq!(
                        chain.admit_counting(&chain.material(prior, context)),
                        refused,
                        "{label}: the prior revision's policy at context {context}"
                    );
                }
            }
        }
        // The fresh success on the same pool after rotating out: written and signed.
        let last = &records_of[2];
        assert_stored_and_signed(
            &chain,
            &chain.material(&revisions[2], last.body.lifecycle.activation_height),
        );
        assert_eq!(
            chain
                .governance()
                .prior_revisions
                .iter()
                .map(|revision| revision.audit_policy_digest)
                .collect::<Vec<_>>(),
            vec![revisions[0].policy_digest, revisions[1].policy_digest],
            "{label}: the lineage keeps every earlier revision"
        );
    }
}

/// The addition installs an empty table through the actual release selection.
fn padded_chain(effective: u64) -> MaskChainV1 {
    let chain = MaskChainV1::new(PrivateSettlementPolicyV1 {
        current_limits: limits(&EVERY_CLASS),
        pending_update: Some(PrivateSettlementPolicyUpdateV1 {
            scheduled_at_height: 1,
            effective_at_height: effective,
            next_limits: limits(&[KIB16]),
        }),
        ..PrivateSettlementPolicyV1::protocol_default()
    });
    crate::runtime::activate_additions_for_testing(
        &chain.state.world,
        "iroha.private_settlement.padding.v1",
    )
    .expect("activate only the padding addition");
    chain
}

#[test]
fn private_settlement_padding_requires_the_selected_writers_and_governance_permission() {
    use crate::smartcontracts::isi::execute_borrowed_instruction;
    use iroha_data_model::isi::private_settlement::{
        ActivatePaddedPrivateSettlementPoolV1, RotatePaddedPrivateSettlementPoolPolicyV1,
    };

    let first = restricted_governance(&audit_policy(1, KIB4), 1, 2);
    let second = restricted_governance(&audit_policy(2, KIB16), 2, 3);
    let activate = ActivatePaddedPrivateSettlementPoolV1 {
        activation: activation(&first),
        capsule_padding: KIB4,
    };
    let rotate = RotatePaddedPrivateSettlementPoolPolicyV1 {
        rotation: rotation(&first, &second),
        capsule_padding: KIB16,
    };
    let baseline = MaskChainV1::new(PrivateSettlementPolicyV1::protocol_default());
    let mut block = baseline.state.block(header(2));
    let mut tx = block.transaction();
    tx.world
        .add_account_permission(&ALICE_ID, Permission::from(CanEnactGovernance));
    assert!(execute_borrowed_instruction(&activate.clone().into(), &ALICE_ID, &mut tx).is_err());
    assert!(tx.world.private_settlement_governance.is_empty());
    assert!(tx.world.private_settlement_padding.is_empty());
    drop(tx);
    drop(block);

    let chain = padded_chain(4);
    for (height, instruction) in [(2, activate.into()), (3, rotate.into())] {
        let mut block = chain.state.block(header(height));
        let mut tx = block.transaction();
        let before = tx.world.private_settlement_padding.len();
        assert!(
            execute_borrowed_instruction(&instruction, &iroha_test_samples::BOB_ID, &mut tx)
                .is_err()
        );
        assert_eq!(tx.world.private_settlement_padding.len(), before);
        tx.world
            .add_account_permission(&ALICE_ID, Permission::from(CanEnactGovernance));
        execute_borrowed_instruction(&instruction, &ALICE_ID, &mut tx).unwrap();
        if height == 2 {
            // An activation has no predecessor, even at its own inclusion height.
            let fake_retry = RotatePaddedPrivateSettlementPoolPolicyV1 {
                rotation: rotation(&second, &first),
                capsule_padding: KIB4,
            };
            fake_retry.rotation.validate().unwrap();
            assert!(fake_retry.execute(&ALICE_ID, &mut tx).is_err());
        }
        assert_eq!(tx.world.private_settlement_padding.len(), before + 1);
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    assert_eq!(
        chain.governance().governance_digest,
        second.governance_digest
    );
}

#[test]
fn private_settlement_padding_activation_at_boundary_and_exact_retry() {
    use crate::smartcontracts::isi::execute_borrowed_instruction;
    use iroha_data_model::isi::private_settlement::ActivatePaddedPrivateSettlementPoolV1;
    let policy = audit_policy(1, KIB4);
    let first = restricted_governance(&policy, 1, 2);
    let request = ActivatePaddedPrivateSettlementPoolV1 {
        activation: activation(&first),
        capsule_padding: KIB4,
    };
    for already_installed in [false, true] {
        let chain = padded_chain(3);
        if already_installed {
            chain.govern(2, request.clone());
        } else {
            chain.advance(2);
        }
        let mut block = chain.state.block(header(3));
        let mut tx = block.transaction();
        tx.world
            .add_account_permission(&ALICE_ID, Permission::from(CanEnactGovernance));
        // Both old envelopes must be refused while the new bindings are active.
        assert!(
            execute_borrowed_instruction(&activation(&first).into(), &ALICE_ID, &mut tx).is_err()
        );
        let next = restricted_governance(&audit_policy(2, KIB16), 2, 3);
        assert!(
            execute_borrowed_instruction(&rotation(&first, &next).into(), &ALICE_ID, &mut tx)
                .is_err()
        );
        assert_eq!(
            request.clone().execute(&ALICE_ID, &mut tx).is_ok(),
            already_installed
        );
        if already_installed {
            let mut substituted = request.clone();
            substituted.capsule_padding = KIB16;
            assert!(substituted.execute(&ALICE_ID, &mut tx).is_err());
        }
        let expected = usize::from(already_installed);
        assert_eq!(tx.world.private_settlement_governance.len(), expected);
        assert_eq!(tx.world.private_settlement_padding.len(), expected);
        assert_eq!(tx.world.private_settlement_pools.len(), expected);
        assert_eq!(tx.world.private_settlement_roots.len(), expected);
    }
}

#[test]
fn private_settlement_padding_rotation_keeps_archive_and_refusals_are_atomic() {
    use iroha_data_model::{
        isi::private_settlement::{
            ActivatePaddedPrivateSettlementPoolV1, RotatePaddedPrivateSettlementPoolPolicyV1,
        },
        nexus::PrivateSettlementPaddingKeyV1,
    };
    let chain = padded_chain(4);
    let origin = restricted_governance(&audit_policy(1, KIB16), 1, 2);
    chain.govern(
        2,
        ActivatePaddedPrivateSettlementPoolV1 {
            activation: activation(&origin),
            capsule_padding: KIB16,
        },
    );
    let old_policy = audit_policy(2, KIB256);
    let second = restricted_governance(&old_policy, 2, 3);
    chain.govern(
        3,
        RotatePaddedPrivateSettlementPoolPolicyV1 {
            rotation: rotation(&origin, &second),
            capsule_padding: KIB256,
        },
    );
    let current = chain.governance();
    let excluded = restricted_governance(&audit_policy(3, KIB4), 3, 4);
    let permitted_policy = audit_policy(3, KIB16);
    let permitted = restricted_governance(&permitted_policy, 3, 4);
    let mut block = chain.state.block(header(4));
    let mut tx = block.transaction();
    tx.world
        .add_account_permission(&ALICE_ID, Permission::from(CanEnactGovernance));
    let head = tx
        .world
        .private_settlement_pools
        .get(&pool_key())
        .unwrap()
        .clone();
    for (predecessor, replacement, class) in
        [(&second, &excluded, KIB4), (&origin, &permitted, KIB16)]
    {
        let result = RotatePaddedPrivateSettlementPoolPolicyV1 {
            rotation: rotation(predecessor, replacement),
            capsule_padding: class,
        }
        .execute(&ALICE_ID, &mut tx);
        assert!(result.is_err());
        assert_eq!(
            tx.world.private_settlement_governance.get(&pool_key()),
            Some(&current)
        );
        assert_eq!(
            tx.world.private_settlement_pools.get(&pool_key()),
            Some(&head)
        );
        assert_eq!(tx.world.private_settlement_padding.len(), 2);
        assert_eq!(tx.world.private_settlement_roots.len(), 1);
    }
    let mut request = RotatePaddedPrivateSettlementPoolPolicyV1 {
        rotation: rotation(&second, &permitted),
        capsule_padding: KIB16,
    };
    request.clone().execute(&ALICE_ID, &mut tx).unwrap();
    request.clone().execute(&ALICE_ID, &mut tx).unwrap();
    let stale_retry = RotatePaddedPrivateSettlementPoolPolicyV1 {
        rotation: rotation(&origin, &permitted),
        capsule_padding: KIB16,
    };
    stale_retry.rotation.validate().unwrap();
    assert!(stale_retry.execute(&ALICE_ID, &mut tx).is_err());
    request.clone().execute(&ALICE_ID, &mut tx).unwrap();
    request.capsule_padding = KIB4;
    assert!(request.execute(&ALICE_ID, &mut tx).is_err());
    assert_eq!(tx.world.private_settlement_padding.len(), 3);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    chain.height.set(4);
    let installed = chain.governance();
    let historical = installed.policy_revision_at(&old_policy, 3).unwrap();
    let view = chain.state.view();
    let world = view.world();
    let old_key = PrivateSettlementPaddingKeyV1 {
        pool: pool_key(),
        revision: 2,
    };
    let row = world.private_settlement_padding.get(&old_key).unwrap();
    assert_eq!(row.governance, historical);
    assert_eq!(row.capsule_padding, KIB256);
    assert!(world.private_settlement_padding_matches(pool_key(), historical, KIB256));
    assert!(!world.private_settlement_padding_matches(pool_key(), historical, KIB16));
    assert_eq!(
        world
            .private_settlement_pools
            .get(&pool_key())
            .unwrap()
            .root(),
        head.root()
    );
    drop(view);
    assert_stored_and_signed(&chain, &chain.material(&permitted_policy, 4));
}
