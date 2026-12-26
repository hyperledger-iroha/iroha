//! Byte vectors and structural regressions for priced private settlement.
//!
//! Certificates in these fixtures carry placeholder signature bytes: this crate
//! checks shape, suites and bindings only. Signature verification is tested in core.

use super::*;
use crate::{
    block::BlockHeader,
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_BLS_BYTES_V1,
        PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1, PrivateSettlementAuthorityCatalogV1,
        PrivateSettlementBundleLegMaterialV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementDeltaV1, PrivateSettlementLegCommitmentV1,
        PrivateSettlementMemberSignatureV1, PrivateSettlementMlDsa65QuorumV1,
        PrivateSettlementPhaseV1, PrivateSettlementProofIntentV1,
        PrivateSettlementQuorumSignatureV1, PrivateSettlementValidationError,
    },
    privacy::{
        PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1,
        PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1, PrivacyCommitmentV1,
        PrivacyEncryptedOutputV1, PrivacyEncryptionKeyV1, PrivacyNullifierV1, PrivacyRecipientIdV1,
        PrivacyRootV1,
    },
    transaction::FeePaymentIntent,
};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_model_base::{
    peer::PeerId,
    topology::{DataSpaceId, LaneId},
};
use norito::json::JsonKeyCodec;

/// Deterministic priced-settlement fixtures shared by the model tests.
pub(crate) mod fixtures {
    use super::*;

    /// One complete priced settlement: pool, barrier and both Commit certificates.
    pub(crate) struct PricedFixtureV1 {
        pub(crate) network_id: NetworkId,
        pub(crate) owner: AccountId,
        pub(crate) creation_nonce: [u8; 32],
        pub(crate) config: SwapPoolConfigV1,
        pub(crate) predecessor: SwapPoolHeadV1,
        pub(crate) barrier: PricedPrepareBarrierV1,
        pub(crate) commits: [PricedPhaseCertificateV1; 2],
    }

    pub(crate) fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new([
            1,
        ])))
    }

    pub(crate) fn account(seed: u8) -> AccountId {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }

    pub(crate) fn route(dataspace: u64) -> PrivateSettlementRouteV1 {
        PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(dataspace),
            lane_id: LaneId::new(u32::try_from(dataspace).expect("fixture lane fits u32")),
            lane_incarnation: Hash::new(dataspace.to_le_bytes()),
        }
    }

    fn bytes32(label: &[u8], index: u8, slot: u8) -> [u8; 32] {
        Hash::new_from_chunks(&[b"priced-settlement-fixture-v1", label, &[index], &[slot]]).into()
    }

    pub(crate) fn leg_material(ordinal: u8) -> PrivateSettlementBundleLegMaterialV1 {
        PrivateSettlementBundleLegMaterialV1 {
            ordinal,
            route: route(u64::from(ordinal) + 1),
            pool_id: PrivacyPoolIdV1::new([ordinal + 1; 32]),
            asset_binding_commitment: Hash::new([ordinal + 40]),
            audit_policy_digest: Hash::new([ordinal + 70]),
        }
    }

    pub(crate) fn delta(
        bundle_id: Hash,
        leg: &PrivateSettlementBundleLegMaterialV1,
    ) -> PrivateSettlementDeltaV1 {
        let index = leg.ordinal;
        let output_commitments = (0_u8..3)
            .map(|slot| PrivacyCommitmentV1::new(bytes32(b"commitment", index, slot)))
            .collect::<Vec<_>>();
        let encrypted_outputs = output_commitments
            .iter()
            .copied()
            .zip(0_u8..)
            .map(|(commitment, slot)| {
                let mut ciphertext =
                    vec![slot + 1; PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_BYTES_V1];
                ciphertext[..4]
                    .copy_from_slice(&PRIVACY_IVM_PRIVATE_HYBRID_ENCRYPTED_OUTPUT_MAGIC_V1);
                PrivacyEncryptedOutputV1 {
                    recipient: PrivacyRecipientIdV1::new(bytes32(b"recipient", index, slot)),
                    ephemeral_public_key: PrivacyEncryptionKeyV1::new(bytes32(
                        b"encryption-key",
                        index,
                        slot,
                    )),
                    commitment,
                    ciphertext,
                }
            })
            .collect();
        PrivateSettlementDeltaV1 {
            account_batch_digest: None,
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            bundle_id,
            leg_ordinal: leg.ordinal,
            route: leg.route,
            pool_id: leg.pool_id,
            asset_binding_commitment: leg.asset_binding_commitment,
            anchor_root: PrivacyRootV1::new(bytes32(b"anchor-root", index, 0)),
            anchor_epoch: 7,
            nullifiers: (0_u8..2)
                .map(|slot| PrivacyNullifierV1::new(bytes32(b"nullifier", index, slot)))
                .collect(),
            output_commitments,
            encrypted_outputs,
            statement_digest: Hash::prehashed(bytes32(b"statement", index, 0)),
            proof_digest: Hash::prehashed(bytes32(b"proof", index, 0)),
            capsule_digest: Hash::prehashed(bytes32(b"capsule", index, 0)),
            audit_policy_digest: leg.audit_policy_digest,
            audit_key_epoch: 3,
        }
    }

    /// A four-validator committee authority for `route`, keyed by `seed`.
    pub(crate) fn authority(
        route: PrivateSettlementRouteV1,
        seed: u8,
    ) -> PrivateSettlementCommitteeAuthorityV1 {
        let keys = (0_u8..4)
            .map(|index| KeyPair::from_seed(vec![seed + index; 32], Algorithm::BlsNormal))
            .collect::<Vec<_>>();
        let validators = keys
            .iter()
            .map(|key| PeerId::from(key.public_key().clone()))
            .collect::<Vec<_>>();
        let validator_pops = keys
            .iter()
            .map(|key| {
                iroha_crypto::bls_normal_pop_prove(key.private_key())
                    .expect("fixture BLS proof of possession")
            })
            .collect();
        PrivateSettlementCommitteeAuthorityV1 {
            route,
            validator_set_hash: HashOf::new(&validators),
            validators,
            validator_pops,
        }
    }

    /// A placeholder ML-DSA-65 member signature, for suite-mismatch cases.
    pub(crate) fn mldsa_member_signature(fill: u8) -> PrivateSettlementMemberSignatureV1 {
        PrivateSettlementMemberSignatureV1::MlDsa65(
            [fill; PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1].into(),
        )
    }

    /// A placeholder ML-DSA-65 quorum signature, for suite-mismatch cases.
    pub(crate) fn mldsa_quorum_signature(fill: u8) -> PrivateSettlementQuorumSignatureV1 {
        PrivateSettlementQuorumSignatureV1::MlDsa65(PrivateSettlementMlDsa65QuorumV1 {
            signatures: core::array::from_fn(|index| {
                [fill.wrapping_add(u8::try_from(index).expect("three"));
                    PRIVATE_SETTLEMENT_ML_DSA_65_SIGNATURE_BYTES_V1]
                    .into()
            }),
        })
    }

    fn certificate(
        body: PricedPhaseBodyV1,
        signers_bitmap: u8,
        fill: u8,
    ) -> PricedPhaseCertificateV1 {
        PricedPhaseCertificateV1 {
            authority_catalog_index: body.leg_ordinal,
            body,
            signers_bitmap,
            quorum_signature: PrivateSettlementQuorumSignatureV1::BlsNormal(
                [fill; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
            ),
        }
    }

    /// Recompute every digest that depends on the barrier's current content.
    ///
    /// Negative tests mutate one field and reseal, so the mutated field is
    /// the only inconsistency left.
    pub(crate) fn reseal(barrier: &mut PricedPrepareBarrierV1) {
        for index in 0..2 {
            if let Ok(body) = priced_phase_body_v1(
                &barrier.manifest,
                &barrier.authorities,
                index,
                PrivateSettlementPhaseV1::Prepare,
                None,
            ) {
                barrier.prepares[index].body = body;
            }
        }
        barrier.prepared_bundle_digest = barrier
            .computed_prepared_bundle_digest()
            .expect("fixture prepared digest");
    }

    /// Recompute the intent's identifier, the statement's binding and the seals.
    pub(crate) fn reseal_intent(barrier: &mut PricedPrepareBarrierV1) {
        let intent = &mut barrier.manifest.intent;
        intent.bundle_id = intent.computed_bundle_id().expect("fixture bundle id");
        barrier.manifest.swap_statement.intent_digest =
            intent.proof_binding_digest().expect("fixture binding");
        let bundle_id = intent.bundle_id.0;
        for (leg, delta) in barrier.manifest.legs.iter_mut().zip(&mut barrier.deltas) {
            delta.bundle_id = bundle_id;
            leg.delta_digest = delta.digest().expect("fixture delta digest");
        }
        reseal(barrier);
    }

    /// Both Commit certificates of `barrier`, with placeholder aggregates.
    pub(crate) fn commits(barrier: &PricedPrepareBarrierV1) -> [PricedPhaseCertificateV1; 2] {
        let commit = |index: usize| {
            certificate(
                barrier
                    .expected_phase_body(index, PrivateSettlementPhaseV1::Commit)
                    .expect("fixture Commit body"),
                0b1011,
                0xA2,
            )
        };
        [commit(0), commit(1)]
    }

    /// Build a complete fixture. `ordinals` is `[paying, delivering]`.
    pub(crate) fn fixture(direction: SwapDirectionV1, ordinals: [u8; 2]) -> PricedFixtureV1 {
        let [paying, delivering] = ordinals;
        let network_id = network();
        let owner = account(0x71);
        let creation_nonce = [0x33; 32];
        let pool_id =
            private_swap_pool_id_v1(&network_id, &owner, &creation_nonce).expect("fixture pool id");
        let legs = [leg_material(0), leg_material(1)];
        let binding = |ordinal: u8| {
            let leg = &legs[usize::from(ordinal)];
            SwapAssetBindingV1 {
                route: leg.route,
                note_pool_id: leg.pool_id,
                asset_binding_commitment: leg.asset_binding_commitment,
            }
        };
        let (base, quote) = match direction {
            SwapDirectionV1::BaseIn => (binding(paying), binding(delivering)),
            SwapDirectionV1::QuoteIn => (binding(delivering), binding(paying)),
        };
        let config = SwapPoolConfigV1 {
            pool_id,
            base,
            quote,
            base_scale: 2,
            quote_scale: 6,
            fee_pips: 3_000,
            bin_step: 25,
            first_bin_id: -32,
            depth: PRIVATE_SWAP_DEPTH_V1,
            max_visits: PRIVATE_SWAP_MAX_VISITS_V1,
            rule: SwapRuleV1::LadderV1,
        };
        config.validate().expect("fixture pool configuration");
        let predecessor = SwapPoolHeadV1 {
            epoch: 4,
            active_rank: 10,
            root: SwapBookRootV1::new([0x21; 32]),
        };
        let new_active_rank = match direction {
            SwapDirectionV1::BaseIn => 8,
            SwapDirectionV1::QuoteIn => 12,
        };
        let expiry_height = 100;
        let order_cm = private_swap_order_commitment_v1(
            &pool_id,
            direction,
            1_000_000,
            990_000,
            &[0x44; 32],
            expiry_height,
            &[0x45; 32],
        );
        let swap = PrivateSwapTermV1 {
            pool_id,
            config_digest: config.digest(),
            direction,
            paying_ordinal: paying,
            delivering_ordinal: delivering,
            order_cm,
            predecessor,
        };
        let intent = PricedSettlementIntentV1::new(
            network_id,
            10,
            expiry_height,
            account(0x51),
            None,
            FeePaymentIntent::authority(Vec::new(), None),
            Hash::new([4]),
            0,
            legs,
            swap,
        )
        .expect("fixture intent");
        let deltas = [
            delta(intent.bundle_id.0, &legs[0]),
            delta(intent.bundle_id.0, &legs[1]),
        ];
        let leg_commitment = |index: u8| {
            let leg = &legs[usize::from(index)];
            PrivateSettlementLegCommitmentV1 {
                ordinal: leg.ordinal,
                route: leg.route,
                pool_id: leg.pool_id,
                asset_binding_commitment: leg.asset_binding_commitment,
                audit_policy_digest: leg.audit_policy_digest,
                payload_digest: Hash::new([index + 90]),
                availability_certificate_digest: Hash::new([index + 100]),
                delta_digest: deltas[usize::from(index)]
                    .digest()
                    .expect("fixture delta digest"),
            }
        };
        let slot = |ordinal: u8, memo: u8| SwapSlotV1 {
            commitment: deltas[usize::from(ordinal)].output_commitments[0],
            memo: [memo; 32],
        };
        let swap_statement = LedgerSwapStatementV1 {
            protocol: PRIVATE_SWAP_PROTOCOL_V1,
            profile: PRIVATE_SWAP_PROFILE_APX1,
            network_id,
            pool_id,
            config_digest: config.digest(),
            direction,
            old: predecessor,
            new_active_rank,
            new_root: SwapBookRootV1::new([0x22; 32]),
            paying: slot(paying, 0x46),
            delivering: slot(delivering, 0x47),
            order_cm,
            intent_digest: intent.proof_binding_digest().expect("fixture binding"),
            expiry_height,
        };
        let manifest = PricedPrivateSettlementV1 {
            intent,
            legs: [leg_commitment(0), leg_commitment(1)],
            leg_statement_digests: [deltas[0].statement_digest, deltas[1].statement_digest],
            swap_statement,
            swap_statement_digest: SwapStatementDigestV1::new([0x48; 48]),
            swap_proof_digest: private_swap_proof_digest_v1(
                b"priced settlement swap proof fixture\0",
            ),
            shared_evidence_digest: Hash::new([0x49]),
        };
        let routes = manifest.routes();
        let authorities = priced_authority_catalog_from_leg_authorities_v1(
            &routes,
            &[authority(routes[0], 0xB0), authority(routes[1], 0xB0)],
        )
        .expect("fixture authority catalog");
        let prepare = |index: usize| {
            certificate(
                priced_phase_body_v1(
                    &manifest,
                    &authorities,
                    index,
                    PrivateSettlementPhaseV1::Prepare,
                    None,
                )
                .expect("fixture Prepare body"),
                0b0111,
                0xA1,
            )
        };
        let prepares = [prepare(0), prepare(1)];
        let barrier = PricedPrepareBarrierV1::new(manifest, authorities, deltas, prepares)
            .expect("fixture barrier");
        let commits = commits(&barrier);
        PricedFixtureV1 {
            network_id,
            owner,
            creation_nonce,
            config,
            predecessor,
            barrier,
            commits,
        }
    }

    pub(crate) const fn position(height: u64, transaction_index: u32) -> LedgerPositionV1 {
        LedgerPositionV1 {
            height,
            transaction_index,
        }
    }

    impl PricedFixtureV1 {
        pub(crate) fn pool_record(&self) -> SwapPoolRecordV1 {
            SwapPoolRecordV1 {
                owner: self.owner.clone(),
                creation_nonce: self.creation_nonce,
                config: self.config,
                config_digest: self.config.digest(),
                initial_head: SwapPoolHeadV1 {
                    epoch: 0,
                    active_rank: 5,
                    root: SwapBookRootV1::new([0x20; 32]),
                },
                head: self.predecessor,
            }
        }

        pub(crate) fn note_policy_revisions() -> [Hash; 2] {
            [Hash::new([0x61]), Hash::new([0x62])]
        }

        pub(crate) fn commit_record(
            &self,
            ordinal: usize,
            recorded_at: LedgerPositionV1,
        ) -> PricedCommitRecordV1 {
            PricedCommitRecordV1 {
                certificate: self.commits[ordinal].clone(),
                recorded_at,
            }
        }

        pub(crate) fn registration(&self) -> PricedRegistrationV1 {
            PricedRegistrationV1 {
                barrier: self.barrier.clone(),
                registered_at: position(20, 3),
                recorded: [None, None],
                completion_capture: PricedCompletionCaptureV1::protocol_default(),
                note_policy_revisions: Self::note_policy_revisions(),
            }
        }

        /// A receipt whose legs were recorded at the two given positions.
        pub(crate) fn receipt(
            &self,
            recorded_at: [LedgerPositionV1; 2],
        ) -> PricedSettlementReceiptV1 {
            PricedSettlementReceiptV1 {
                version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
                barrier: self.barrier.clone(),
                registered_at: position(20, 3),
                commits: [
                    self.commit_record(0, recorded_at[0]),
                    self.commit_record(1, recorded_at[1]),
                ],
                finalized_at: recorded_at[0].max(recorded_at[1]),
                successor: self
                    .barrier
                    .manifest
                    .swap_statement
                    .successor()
                    .expect("fixture successor"),
                note_policy_revisions: Self::note_policy_revisions(),
            }
        }

        pub(crate) fn release(&self) -> PricedSettlementReleaseV1 {
            PricedSettlementReleaseV1 {
                version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
                barrier: self.barrier.clone(),
                registered_at: position(20, 3),
                recorded: [None, Some(self.commit_record(1, position(30, 0)))],
                released_at: position(101, 0),
                note_policy_revisions: Self::note_policy_revisions(),
            }
        }
    }
}

use fixtures::{fixture, position, reseal, reseal_intent};

const BASE_IN: SwapDirectionV1 = SwapDirectionV1::BaseIn;
const QUOTE_IN: SwapDirectionV1 = SwapDirectionV1::QuoteIn;

fn hash_hex(hash: &Hash) -> String {
    hex::encode(AsRef::<[u8; Hash::LENGTH]>::as_ref(hash))
}

fn norito_roundtrip<T>(value: &T)
where
    T: norito::NoritoSerialize
        + for<'de> norito::NoritoDeserialize<'de>
        + PartialEq
        + std::fmt::Debug,
{
    let bytes = norito::encode_canonical(value).expect("canonical frame");
    let decoded: T = norito::decode_canonical(&bytes).expect("canonical frame decodes");
    assert_eq!(&decoded, value);
}

fn json_roundtrip<T>(value: &T)
where
    T: norito::json::JsonSerialize + norito::json::JsonDeserialize + PartialEq + std::fmt::Debug,
{
    let json = norito::json::to_value(value).expect("JSON value");
    let decoded: T = norito::json::from_value(json).expect("JSON value decodes");
    assert_eq!(&decoded, value);
}

fn roundtrip<T>(value: &T)
where
    T: norito::NoritoSerialize
        + for<'de> norito::NoritoDeserialize<'de>
        + norito::json::JsonSerialize
        + norito::json::JsonDeserialize
        + PartialEq
        + std::fmt::Debug,
{
    norito_roundtrip(value);
    json_roundtrip(value);
}

/// The configuration of the independently computed vectors: every byte is
/// spelled out, so a second implementation can reproduce the digest.
fn vector_config() -> SwapPoolConfigV1 {
    let binding = |dataspace: u64, incarnation: u8, pool: u8, asset: u8| SwapAssetBindingV1 {
        route: PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(dataspace),
            lane_id: LaneId::new(u32::try_from(dataspace).expect("fixture lane fits u32")),
            // Odd fill bytes: `Hash::prehashed` leaves them unchanged.
            lane_incarnation: Hash::prehashed([incarnation; 32]),
        },
        note_pool_id: PrivacyPoolIdV1::new([pool; 32]),
        asset_binding_commitment: Hash::prehashed([asset; 32]),
    };
    SwapPoolConfigV1 {
        pool_id: SwapPoolIdV1::new([0x50; 32]),
        base: binding(1, 0x11, 0x01, 0x41),
        quote: binding(2, 0x13, 0x02, 0x43),
        base_scale: 2,
        quote_scale: 6,
        fee_pips: 3_000,
        bin_step: 25,
        first_bin_id: -32,
        depth: 6,
        max_visits: 4,
        rule: SwapRuleV1::LadderV1,
    }
}

// ---------------------------------------------------------------------------
// Identities and byte vectors
// ---------------------------------------------------------------------------

#[test]
fn ledger_hash_is_the_ordinary_helper_convention() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let material = &fixture.barrier.manifest.intent.material;
    let ordinary = PrivateSettlementProofIntentV1::new(
        material.network_id,
        material.authority_context_height,
        material.expiry_height,
        material.sponsor().clone(),
        material.sponsor_policy().expect("bound sponsor").cloned(),
        fixture.barrier.manifest.intent.public_fee_intent.clone(),
        material.reimbursement_terms_commitment,
        material.reimbursement_leg_ordinal,
        material.legs.clone(),
    )
    .expect("ordinary intent from the same material");
    // The same domain and material give the ordinary helper's bytes.
    let ordinary_domain = b"iroha:nexus:private-settlement:bundle-id:v1\0";
    assert_eq!(
        priced_canonical_hash(ordinary_domain, material).expect("ledger hash"),
        ordinary.computed_bundle_id().expect("ordinary bundle id")
    );
    // And the formula is domain, little-endian frame length, canonical frame.
    let frame = norito::encode_canonical(material).expect("canonical material");
    let length = u64::try_from(frame.len()).expect("frame length fits u64");
    assert_eq!(
        priced_canonical_hash(ordinary_domain, material).expect("ledger hash"),
        Hash::new_from_chunks(&[ordinary_domain, &length.to_le_bytes(), &frame])
    );
    let preimage = priced_signature_preimage(ordinary_domain, material).expect("preimage");
    assert_eq!(
        preimage,
        [
            ordinary_domain.as_slice(),
            length.to_le_bytes().as_slice(),
            frame.as_slice(),
        ]
        .concat()
    );
}

#[test]
fn configuration_digest_matches_the_independent_vector() {
    // Computed outside this crate with a plain SHA-256 over the documented
    // preimage. The final byte is even: a `Hash` could not hold this value.
    let config = vector_config();
    assert_eq!(
        hex::encode(config.digest().as_bytes()),
        "ebed348f0ec33d5e8460c2bafca4985bffe2f886a782a47ac0350dc59db8bda6"
    );
    let mut other_fee = config;
    other_fee.fee_pips = 3_001;
    assert_eq!(
        hex::encode(other_fee.digest().as_bytes()),
        "8ca6fa4b8ecc594fc1f05232cd4b1fd700b4095b60a082564a054c3481798b12"
    );
}

#[test]
fn configuration_digest_binds_every_field() {
    let config = vector_config();
    let digest = config.digest();
    let mutations: [fn(&mut SwapPoolConfigV1); 15] = [
        |config| config.pool_id = SwapPoolIdV1::new([0x51; 32]),
        |config| config.base.route.dataspace_id = DataSpaceId::new(3),
        |config| config.base.route.lane_id = LaneId::new(9),
        |config| config.base.route.lane_incarnation = Hash::prehashed([0x15; 32]),
        |config| config.base.note_pool_id = PrivacyPoolIdV1::new([0x03; 32]),
        |config| config.base.asset_binding_commitment = Hash::prehashed([0x45; 32]),
        |config| config.quote.note_pool_id = PrivacyPoolIdV1::new([0x04; 32]),
        |config| core::mem::swap(&mut config.base, &mut config.quote),
        |config| config.base_scale = 3,
        |config| config.quote_scale = 7,
        |config| config.fee_pips = 2_999,
        |config| config.bin_step = 26,
        |config| config.first_bin_id = -31,
        |config| config.depth = 5,
        |config| config.max_visits = 3,
    ];
    let mut seen = std::collections::BTreeSet::from([digest]);
    for mutate in mutations {
        let mut changed = config;
        mutate(&mut changed);
        assert!(
            seen.insert(changed.digest()),
            "a configuration field is not bound"
        );
    }
    // The scales are separate bytes, not a commutative pair.
    let mut swapped_scales = config;
    core::mem::swap(
        &mut swapped_scales.base_scale,
        &mut swapped_scales.quote_scale,
    );
    assert!(seen.insert(swapped_scales.digest()));
}

#[test]
fn order_commitment_matches_independent_vectors_in_both_directions() {
    let pool_id = SwapPoolIdV1::new([0x50; 32]);
    let commit = |direction, blind: u8| {
        hex::encode(
            private_swap_order_commitment_v1(
                &pool_id,
                direction,
                1_000_000,
                990_000,
                &[0x44; 32],
                100,
                &[blind; 32],
            )
            .as_bytes(),
        )
    };
    assert_eq!(
        commit(BASE_IN, 0x45),
        "f52562750ecb406227eee8ade6ea58b4ad2517def0d97ded2d7bed4d54330141"
    );
    // Even final byte.
    assert_eq!(
        commit(BASE_IN, 0x46),
        "93746f3962e64f1457f7ce725ce4265bc54595d6a3f5d07af0c0a23d72415c7c"
    );
    // Even final byte.
    assert_eq!(
        commit(QUOTE_IN, 0x45),
        "ba09fc8eb595c5d5efdf5e765aa354242fc7df0b7c1d49f4872aaf42df5f5ea6"
    );
    assert_eq!(
        commit(QUOTE_IN, 0x46),
        "d92bebdf7b68e1d53bce75c57cdae0825f1b5c3c36614c41e148efcf03b8c813"
    );
    assert_eq!(BASE_IN.apx_tag(), 1);
    assert_eq!(QUOTE_IN.apx_tag(), 0);
}

#[test]
fn order_commitment_binds_every_term() {
    let pool_id = SwapPoolIdV1::new([0x50; 32]);
    let base = private_swap_order_commitment_v1(&pool_id, BASE_IN, 7, 5, &[1; 32], 100, &[2; 32]);
    let others = [
        private_swap_order_commitment_v1(
            &SwapPoolIdV1::new([0x51; 32]),
            BASE_IN,
            7,
            5,
            &[1; 32],
            100,
            &[2; 32],
        ),
        private_swap_order_commitment_v1(&pool_id, QUOTE_IN, 7, 5, &[1; 32], 100, &[2; 32]),
        private_swap_order_commitment_v1(&pool_id, BASE_IN, 8, 5, &[1; 32], 100, &[2; 32]),
        private_swap_order_commitment_v1(&pool_id, BASE_IN, 7, 6, &[1; 32], 100, &[2; 32]),
        private_swap_order_commitment_v1(&pool_id, BASE_IN, 5, 7, &[1; 32], 100, &[2; 32]),
        private_swap_order_commitment_v1(&pool_id, BASE_IN, 7, 5, &[3; 32], 100, &[2; 32]),
        private_swap_order_commitment_v1(&pool_id, BASE_IN, 7, 5, &[1; 32], 101, &[2; 32]),
        private_swap_order_commitment_v1(&pool_id, BASE_IN, 7, 5, &[1; 32], 100, &[4; 32]),
    ];
    let mut seen = std::collections::BTreeSet::from([base]);
    for other in others {
        assert!(seen.insert(other), "an order term is not bound");
    }
}

#[test]
fn proof_digest_matches_independent_vectors_and_frames_the_length() {
    // Even final byte.
    assert_eq!(
        hex::encode(
            private_swap_proof_digest_v1(b"priced settlement swap proof fixture\0").as_bytes()
        ),
        "638bbfc33464e86b4660252e31ad8856e5ac699d9c60cc33e47691a3109a699c"
    );
    assert_eq!(
        hex::encode(private_swap_proof_digest_v1(b"").as_bytes()),
        "2701df00d8b6a501294431b5b80fb06a1701780125616be5f093f920c0e0221d"
    );
    // Padding is part of the wire.
    assert_ne!(
        private_swap_proof_digest_v1(b"proof"),
        private_swap_proof_digest_v1(b"proof\0")
    );
}

#[test]
fn raw_digest_newtypes_keep_an_even_final_byte() {
    let even = vector_config().digest().into_bytes();
    assert_eq!(even[31] & 1, 0, "the vector must end in an even byte");
    // A ledger `Hash` would silently change the value.
    assert_ne!(
        AsRef::<[u8; Hash::LENGTH]>::as_ref(&Hash::prehashed(even)),
        &even
    );
    roundtrip(&SwapPoolIdV1::new(even));
    roundtrip(&SwapBookRootV1::new(even));
    roundtrip(&SwapConfigDigestV1::new(even));
    roundtrip(&SwapOrderCommitmentV1::new(even));
    roundtrip(&SwapProofDigestV1::new(even));
    let mut wide = [0_u8; 48];
    wide[..32].copy_from_slice(&even);
    wide[47] = 0x02;
    roundtrip(&SwapStatementDigestV1::new(wide));
    assert_eq!(SwapStatementDigestV1::new(wide).into_bytes(), wide);
    assert_eq!(SwapPoolIdV1::new(even).as_bytes(), &even);
    assert!(SwapPoolIdV1::new([0; 32]).is_zero());
    assert!(!SwapPoolIdV1::new(even).is_zero());
    assert!(SwapStatementDigestV1::new([0; 48]).is_zero());
    // The JSON spelling is the lowercase hex of the exact bytes.
    let json = norito::json::to_value(&SwapConfigDigestV1::new(even)).expect("JSON value");
    assert_eq!(json, norito::json::Value::String(hex::encode(even)));
}

#[test]
fn pool_id_is_bound_to_network_owner_and_nonce() {
    let network_id = fixtures::network();
    let owner = fixtures::account(0x71);
    let nonce = [0x33; 32];
    let pool_id = private_swap_pool_id_v1(&network_id, &owner, &nonce).expect("pool id");
    // The documented preimage, rebuilt by hand.
    let owner_bytes = norito::encode_canonical(&owner).expect("canonical owner");
    let mut hash = Sha256::new();
    hash.update(b"iroha:private-swap:pool-id:v1");
    hash.update(network_id.as_bytes());
    hash.update(
        u64::try_from(owner_bytes.len())
            .expect("length")
            .to_le_bytes(),
    );
    hash.update(&owner_bytes);
    hash.update(nonce);
    let expected: [u8; 32] = hash.finalize().into();
    assert_eq!(pool_id.as_bytes(), &expected);

    let other_network =
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new([
            2,
        ])));
    let mut seen = std::collections::BTreeSet::from([pool_id]);
    for other in [
        private_swap_pool_id_v1(&other_network, &owner, &nonce),
        private_swap_pool_id_v1(&network_id, &fixtures::account(0x72), &nonce),
        private_swap_pool_id_v1(&network_id, &owner, &[0x34; 32]),
    ] {
        assert!(seen.insert(other.expect("pool id")));
    }
    // Some nonce gives an identifier with an even final byte; it survives.
    let even = (0_u8..=255)
        .map(|byte| private_swap_pool_id_v1(&network_id, &owner, &[byte; 32]).expect("pool id"))
        .find(|pool_id| pool_id.as_bytes()[31] & 1 == 0)
        .expect("an even pool identifier exists");
    roundtrip(&even);
}

/// Pinned identities of the four role layouts and of one complete settlement.
///
/// These depend on the canonical Norito frames of the embedded records; they
/// were observed from this implementation and pin its wire. The raw SHA-256
/// vectors above were computed independently.
#[test]
fn priced_identity_vectors() {
    use std::fmt::Write as _;

    let layouts = [
        ("base_in_01", BASE_IN, [0, 1]),
        ("base_in_10", BASE_IN, [1, 0]),
        ("quote_in_01", QUOTE_IN, [0, 1]),
        ("quote_in_10", QUOTE_IN, [1, 0]),
    ];
    let mut actual = Vec::new();
    for (name, direction, ordinals) in layouts {
        let fixture = fixture(direction, ordinals);
        let intent = &fixture.barrier.manifest.intent;
        actual.push((format!("{name}.B"), hash_hex(&intent.bundle_id.0)));
        actual.push((
            format!("{name}.I"),
            hash_hex(&intent.proof_binding_digest().expect("binding")),
        ));
    }
    let fixture = fixture(BASE_IN, [0, 1]);
    actual.push((
        "pool_id".to_owned(),
        hex::encode(fixture.config.pool_id.as_bytes()),
    ));
    actual.push((
        "base_in_01.C".to_owned(),
        hex::encode(fixture.config.digest().as_bytes()),
    ));
    actual.push((
        "base_in_01.M".to_owned(),
        hash_hex(
            &fixture
                .barrier
                .manifest
                .manifest_digest()
                .expect("manifest"),
        ),
    ));
    actual.push((
        "base_in_01.D".to_owned(),
        hash_hex(&fixture.barrier.prepared_bundle_digest),
    ));
    let receipt = fixture.receipt([position(21, 0), position(22, 5)]);
    actual.push((
        "base_in_01.R".to_owned(),
        hash_hex(&receipt.digest().expect("receipt")),
    ));
    let commit_body = fixture.commits[1].body;
    actual.push((
        "base_in_01.commit1.body_digest".to_owned(),
        hash_hex(&commit_body.digest().expect("body digest")),
    ));
    actual.push((
        "base_in_01.commit1.signature_preimage_sha256".to_owned(),
        hex::encode(Sha256::digest(
            commit_body.signature_preimage().expect("preimage"),
        )),
    ));
    let expected: [(&str, &str); 15] = PRICED_IDENTITY_VECTORS;
    let mut rendered = String::new();
    for (name, value) in &actual {
        writeln!(rendered, "    (\"{name}\", \"{value}\"),").expect("write vector to string");
    }
    let matches = actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|((name, value), (expected_name, expected_value))| {
                name == expected_name && value == expected_value
            });
    assert!(matches, "priced identity vectors changed:\n{rendered}");
}

const PRICED_IDENTITY_VECTORS: [(&str, &str); 15] = [
    (
        "base_in_01.B",
        "b7f8a57072922c69e8c416631fcb7f5a5f4bbbee8c39fbb6aa7da7863302dc17",
    ),
    (
        "base_in_01.I",
        "0eafbf0609e4c2046b4a02fd0abb36ba058711bb8d63a919bb2475d1dbc23515",
    ),
    (
        "base_in_10.B",
        "65a94a570b7e24d7ad45a8f90ceb73abc06453e403e025f0d0ba71580e250eef",
    ),
    (
        "base_in_10.I",
        "a5050ba39af742b1e2c0301767101cd3aec41299a156e7ef3995600482766415",
    ),
    (
        "quote_in_01.B",
        "10f7eacf89d17a9f625ee5c7b425a01d850dd2eb97c3d1b6d90a63e1e9f5251d",
    ),
    (
        "quote_in_01.I",
        "ed35b24fd77896d582cdac1b798922264d701a5bb874f1008199bf25724926e7",
    ),
    (
        "quote_in_10.B",
        "49d66e00888e26945f4befce84d4d916f912ce49cce7c081018c20cba8a6427b",
    ),
    (
        "quote_in_10.I",
        "c2f535bf09c74d1dad268f694d22b55dfb9d9cefc5394916842594951b3b9d0f",
    ),
    (
        "pool_id",
        "89941f11f99dbbe11a865f0b0cd9ab3e2062fdbbe308a161590b4d6e6e0506bf",
    ),
    (
        "base_in_01.C",
        "762700d1e84ed7869b38f67151fbee8b1bb5ab8cdbf39c09a8631d44fbec46a7",
    ),
    (
        "base_in_01.M",
        "8d621feeadd32afc75505a62ca1f432065e21214fe208bd1da7c4c0879473875",
    ),
    (
        "base_in_01.D",
        "81c8e9f89f0c57c9116249100c12d2e49b37ab9fd2dc7b782b4cdc96758536cb",
    ),
    (
        "base_in_01.R",
        "df68a237a6d6ce7d83f93ab13b9d1fcf9a7e7665dca7b416723804a800c35117",
    ),
    (
        "base_in_01.commit1.body_digest",
        "34a40f61c98b4ed3d99bfe296d3bcfb36fc60fd45eba5e9d12ef8c51a874fe93",
    ),
    (
        "base_in_01.commit1.signature_preimage_sha256",
        "36974b9568b72db05d0574f50b0353a28e9b0fa87adeff0b830abd10b3182831",
    ),
];

#[test]
fn bundle_id_and_binding_follow_their_documented_preimages() {
    for (direction, ordinals) in [
        (BASE_IN, [0, 1]),
        (BASE_IN, [1, 0]),
        (QUOTE_IN, [0, 1]),
        (QUOTE_IN, [1, 0]),
    ] {
        let fixture = fixture(direction, ordinals);
        let intent = &fixture.barrier.manifest.intent;
        let id_material = intent::PricedIdMaterialV1 {
            version: 1,
            ordinary: intent.material.clone(),
            swap: intent.swap,
        };
        let frame = norito::encode_canonical(&id_material).expect("id material");
        assert_eq!(
            intent.bundle_id.0,
            Hash::new_from_chunks(&[
                b"iroha:nexus:priced-private-settlement:bundle-id:v1\0",
                &u64::try_from(frame.len()).expect("length").to_le_bytes(),
                &frame,
            ])
        );
        let binding_material = intent::PricedBindingMaterialV1 {
            version: 1,
            bundle_id: intent.bundle_id,
            ordinary: intent.material.clone(),
            swap: intent.swap,
        };
        let frame = norito::encode_canonical(&binding_material).expect("binding material");
        assert_eq!(
            intent.proof_binding_digest().expect("binding"),
            Hash::new_from_chunks(&[
                b"iroha:nexus:priced-private-settlement:proof-binding:v1\0",
                &u64::try_from(frame.len()).expect("length").to_le_bytes(),
                &frame,
            ])
        );
        assert_eq!(
            PricedSettlementIntentV1::bundle_id_of(&intent.material, &intent.swap)
                .expect("bundle id"),
            intent.bundle_id
        );
        assert_eq!(
            intent.computed_bundle_id().expect("bundle id"),
            intent.bundle_id
        );
        assert_eq!(intent.expiry_height(), 100);
    }
}

#[test]
fn bundle_id_and_binding_separate_direction_ordinals_and_predecessor() {
    let mut ids = std::collections::BTreeSet::new();
    let mut bindings = std::collections::BTreeSet::new();
    for (direction, ordinals) in [
        (BASE_IN, [0, 1]),
        (BASE_IN, [1, 0]),
        (QUOTE_IN, [0, 1]),
        (QUOTE_IN, [1, 0]),
    ] {
        let intent = fixture(direction, ordinals).barrier.manifest.intent;
        assert!(ids.insert(intent.bundle_id));
        assert!(bindings.insert(intent.proof_binding_digest().expect("binding")));
    }
    // Every field of the swap term changes both identities.
    let intent = fixture(BASE_IN, [0, 1]).barrier.manifest.intent;
    let mutations: [fn(&mut PrivateSwapTermV1); 7] = [
        |term| term.pool_id = SwapPoolIdV1::new([0x7a; 32]),
        |term| term.config_digest = SwapConfigDigestV1::new([0x7b; 32]),
        |term| term.order_cm = SwapOrderCommitmentV1::new([0x7c; 32]),
        |term| term.predecessor.epoch += 1,
        |term| term.predecessor.active_rank += 1,
        |term| term.predecessor.root = SwapBookRootV1::new([0x7d; 32]),
        |term| term.direction = QUOTE_IN,
    ];
    for mutate in mutations {
        let mut changed = intent.clone();
        mutate(&mut changed.swap);
        changed.bundle_id = changed.computed_bundle_id().expect("bundle id");
        assert!(ids.insert(changed.bundle_id), "a term field is not in B");
        assert!(
            bindings.insert(changed.proof_binding_digest().expect("binding")),
            "a term field is not in I"
        );
    }
    // The binding also commits to the identifier itself.
    let mut other_id = intent.clone();
    other_id.bundle_id = PricedBundleIdV1(Hash::new([0x7e]));
    assert!(bindings.insert(other_id.proof_binding_digest().expect("binding")));
}

#[test]
fn priced_identity_is_not_the_ordinary_identity() {
    let intent = fixture(BASE_IN, [0, 1]).barrier.manifest.intent;
    let ordinary = PrivateSettlementProofIntentV1::new(
        intent.material.network_id,
        intent.material.authority_context_height,
        intent.material.expiry_height,
        intent.material.sponsor().clone(),
        intent
            .material
            .sponsor_policy()
            .expect("bound sponsor")
            .cloned(),
        intent.public_fee_intent.clone(),
        intent.material.reimbursement_terms_commitment,
        intent.material.reimbursement_leg_ordinal,
        intent.material.legs.clone(),
    )
    .expect("ordinary intent from the same material");
    assert_ne!(ordinary.bundle_id, intent.bundle_id.0);
    assert_ne!(
        ordinary.proof_binding_digest().expect("ordinary binding"),
        intent.proof_binding_digest().expect("priced binding")
    );
    // An ordinary intent that claims the priced identifier fails the
    // ordinary validator: dropping the swap term cannot reuse a priced leg.
    let mut forged = ordinary;
    forged.bundle_id = intent.bundle_id.0;
    assert_eq!(
        forged.validate(),
        Err(PrivateSettlementValidationError::BundleIdMismatch)
    );
    assert_eq!(intent.bundle_id.as_hash(), &intent.bundle_id.0);
}

/// A priced intent carries its sponsor's controller witness in its ordinary
/// material (`specs/account_id_commitment.md` section 6.2): the producer
/// refuses a policy that does not bind the sponsor, and the bound intent validates.
#[test]
fn priced_intent_binds_the_sponsor_policy_before_deriving_its_identity() {
    let original = fixture(BASE_IN, [0, 1]).barrier.manifest.intent;
    let legs: [PrivateSettlementBundleLegMaterialV1; 2] = original
        .material
        .legs
        .clone()
        .try_into()
        .expect("two priced legs");
    let members: Vec<_> = (0xB1..=0xB2_u8)
        .map(|seed| {
            let keypair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            crate::account::MultisigMember::new(keypair.public_key().clone(), 1)
                .expect("sponsor member")
        })
        .collect();
    let policy = crate::account::MultisigPolicy::new(2, members.clone()).expect("sponsor policy");
    let forged = crate::account::MultisigPolicy::new(1, members[..1].to_vec()).expect("forged");
    let multisig = AccountId::new_multisig(policy.clone());
    let construct = |sponsor: &AccountId,
                     sponsor_policy: Option<&crate::account::MultisigPolicy>| {
        PricedSettlementIntentV1::new(
            original.material.network_id,
            original.material.authority_context_height,
            original.material.expiry_height,
            sponsor.clone(),
            sponsor_policy.cloned(),
            original.public_fee_intent.clone(),
            original.material.reimbursement_terms_commitment,
            original.material.reimbursement_leg_ordinal,
            legs.clone(),
            original.swap,
        )
    };
    for (sponsor, sponsor_policy) in [
        (original.material.sponsor(), Some(&policy)),
        (&multisig, None),
        (&multisig, Some(&forged)),
    ] {
        assert_eq!(
            construct(sponsor, sponsor_policy),
            Err(PrivateSwapValidationErrorV1::OrdinaryIntent(
                PrivateSettlementValidationError::SponsorWitness
            ))
        );
    }
    let bound = construct(&multisig, Some(&policy)).expect("bound multisig sponsor");
    assert_eq!(bound.material.sponsor(), &multisig);
    assert_eq!(bound.material.sponsor_policy(), Ok(Some(&policy)));
    assert_eq!(bound.material.validate_sponsor(), Ok(()));
    bound.validate().expect("bound priced intent");
}

#[test]
fn prepared_digest_follows_its_preimage_and_ignores_quorum_encoding() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let barrier = &fixture.barrier;
    assert_eq!(
        barrier.computed_prepared_bundle_digest().expect("D"),
        barrier.prepared_bundle_digest
    );
    // Another valid three-of-four subset certifies the same registration.
    let mut other_quorum = barrier.clone();
    other_quorum.prepares[0].signers_bitmap = 0b1110;
    other_quorum.prepares[1].quorum_signature = PrivateSettlementQuorumSignatureV1::BlsNormal(
        [0xC3; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
    );
    assert_eq!(
        other_quorum.computed_prepared_bundle_digest().expect("D"),
        barrier.prepared_bundle_digest
    );
    assert_ne!(&other_quorum, barrier);
    assert!(other_quorum.quorum_equivalent_to(barrier));
    other_quorum.validate_shape().expect("another quorum");

    // Every certified part changes the digest.
    let mutations: [fn(&mut PricedPrepareBarrierV1); 6] = [
        |barrier| barrier.manifest.shared_evidence_digest = Hash::new([0x90]),
        |barrier| barrier.authorities.leg_roster_indices = vec![0, 1],
        |barrier| barrier.deltas[1].audit_key_epoch += 1,
        |barrier| barrier.prepares[0].body.expiry_height += 1,
        |barrier| barrier.prepares[1].authority_catalog_index = 0,
        |barrier| barrier.deltas.swap(0, 1),
    ];
    let mut seen = std::collections::BTreeSet::from([barrier.prepared_bundle_digest]);
    for mutate in mutations {
        let mut changed = barrier.clone();
        mutate(&mut changed);
        assert!(
            seen.insert(changed.computed_prepared_bundle_digest().expect("D")),
            "a certified part is not in D"
        );
        assert!(!changed.quorum_equivalent_to(barrier));
    }
}

#[test]
fn phase_signature_preimage_is_domain_length_body() {
    let fixture = fixture(QUOTE_IN, [1, 0]);
    for body in [fixture.barrier.prepares[0].body, fixture.commits[1].body] {
        let frame = norito::encode_canonical(&body).expect("canonical body");
        let domain = b"iroha:nexus:priced-private-settlement:phase-signature:v1\0";
        assert_eq!(
            body.signature_preimage().expect("preimage"),
            [
                domain.as_slice(),
                u64::try_from(frame.len())
                    .expect("length")
                    .to_le_bytes()
                    .as_slice(),
                frame.as_slice(),
            ]
            .concat()
        );
        assert_ne!(
            body.digest().expect("body digest"),
            Hash::new(body.signature_preimage().expect("preimage"))
        );
    }
    assert_ne!(
        fixture.barrier.prepares[0]
            .body
            .signature_preimage()
            .expect("preimage"),
        fixture.commits[0]
            .body
            .signature_preimage()
            .expect("preimage")
    );
}

// ---------------------------------------------------------------------------
// Bounds
// ---------------------------------------------------------------------------

#[test]
fn pool_configuration_bounds() {
    let config = fixture(BASE_IN, [0, 1]).config;
    config.validate().expect("fixture configuration");
    assert_eq!(config.bin_count(), Some(64));
    let invalid = Err(PrivateSwapValidationErrorV1::InvalidPoolConfig);
    let rejected: [fn(&mut SwapPoolConfigV1); 17] = [
        |config| config.pool_id = SwapPoolIdV1::new([0; 32]),
        |config| config.depth = 5,
        |config| config.depth = 7,
        |config| config.depth = 32,
        |config| config.base_scale = 29,
        |config| config.quote_scale = 29,
        |config| config.fee_pips = 1_000_000,
        |config| config.bin_step = 0,
        |config| config.bin_step = 100_001,
        |config| config.first_bin_id = -200_001,
        |config| config.first_bin_id = 200_000 - 62,
        |config| config.max_visits = 0,
        |config| config.max_visits = 5,
        |config| config.base.note_pool_id = PrivacyPoolIdV1::new([0; 32]),
        |config| config.quote.asset_binding_commitment = Hash::prehashed([0; 32]),
        |config| config.quote.route.lane_incarnation = Hash::prehashed([0; 32]),
        |config| config.quote.route.dataspace_id = config.base.route.dataspace_id,
    ];
    for mutate in rejected {
        let mut changed = config;
        mutate(&mut changed);
        assert_eq!(changed.validate(), invalid);
    }
    let accepted: [fn(&mut SwapPoolConfigV1); 9] = [
        |config| config.base_scale = 28,
        |config| config.quote_scale = 0,
        |config| config.fee_pips = 999_999,
        |config| config.fee_pips = 0,
        |config| config.bin_step = 1,
        |config| config.bin_step = 100_000,
        |config| config.first_bin_id = -200_000,
        |config| config.first_bin_id = 200_000 - 63,
        |config| config.max_visits = 1,
    ];
    for mutate in accepted {
        let mut changed = config;
        mutate(&mut changed);
        changed.validate().expect("boundary value is admitted");
    }
    assert_eq!(
        SwapPoolConfigV1 {
            depth: 40,
            ..config
        }
        .bin_count(),
        None
    );
}

#[test]
fn pool_configuration_maps_direction_to_bindings() {
    let config = vector_config();
    assert_eq!(config.input_binding(BASE_IN), &config.base);
    assert_eq!(config.output_binding(BASE_IN), &config.quote);
    assert_eq!(config.input_binding(QUOTE_IN), &config.quote);
    assert_eq!(config.output_binding(QUOTE_IN), &config.base);
}

#[test]
fn pool_head_bounds_and_successor() {
    let config = fixture(BASE_IN, [0, 1]).config;
    let head = SwapPoolHeadV1 {
        epoch: 4,
        active_rank: 63,
        root: SwapBookRootV1::new([9; 32]),
    };
    head.validate_for(&config)
        .expect("last rank is inside the book");
    let invalid = Err(PrivateSwapValidationErrorV1::InvalidPoolHead);
    assert_eq!(
        SwapPoolHeadV1 {
            active_rank: 64,
            ..head
        }
        .validate_for(&config),
        invalid
    );
    assert_eq!(
        SwapPoolHeadV1 {
            root: SwapBookRootV1::new([0; 32]),
            ..head
        }
        .validate_for(&config),
        invalid
    );
    assert_eq!(
        head.successor(7, SwapBookRootV1::new([8; 32])),
        Some(SwapPoolHeadV1 {
            epoch: 5,
            active_rank: 7,
            root: SwapBookRootV1::new([8; 32]),
        })
    );
    assert_eq!(
        SwapPoolHeadV1 {
            epoch: u64::MAX,
            ..head
        }
        .successor(7, SwapBookRootV1::new([8; 32])),
        None
    );
}

#[test]
fn visit_count_follows_the_direction() {
    assert_eq!(private_swap_visit_count_v1(BASE_IN, 10, 10), Some(1));
    assert_eq!(private_swap_visit_count_v1(BASE_IN, 10, 7), Some(4));
    assert_eq!(private_swap_visit_count_v1(BASE_IN, 10, 11), None);
    assert_eq!(private_swap_visit_count_v1(QUOTE_IN, 10, 10), Some(1));
    assert_eq!(private_swap_visit_count_v1(QUOTE_IN, 10, 13), Some(4));
    assert_eq!(private_swap_visit_count_v1(QUOTE_IN, 10, 9), None);
    assert_eq!(private_swap_visit_count_v1(QUOTE_IN, 0, u32::MAX), None);
}

#[test]
fn pool_record_validation() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let record = fixture.pool_record();
    record.validate(&fixture.network_id).expect("fixture pool");
    roundtrip(&record);

    let other_network =
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new([
            2,
        ])));
    assert_eq!(
        record.validate(&other_network),
        Err(PrivateSwapValidationErrorV1::InvalidPoolConfig)
    );
    let rejected: [(fn(&mut SwapPoolRecordV1), PrivateSwapValidationErrorV1); 7] = [
        (
            |record| record.owner = fixtures::account(0x72),
            PrivateSwapValidationErrorV1::InvalidPoolConfig,
        ),
        (
            |record| record.creation_nonce = [0x34; 32],
            PrivateSwapValidationErrorV1::InvalidPoolConfig,
        ),
        (
            |record| record.config_digest = SwapConfigDigestV1::new([1; 32]),
            PrivateSwapValidationErrorV1::InvalidPoolConfig,
        ),
        (
            |record| record.config.fee_pips += 1,
            PrivateSwapValidationErrorV1::InvalidPoolConfig,
        ),
        (
            |record| record.initial_head.epoch = 1,
            PrivateSwapValidationErrorV1::InvalidPoolHead,
        ),
        (
            |record| record.head.active_rank = 64,
            PrivateSwapValidationErrorV1::InvalidPoolHead,
        ),
        (
            |record| {
                record.head = SwapPoolHeadV1 {
                    epoch: 0,
                    active_rank: 6,
                    root: record.initial_head.root,
                }
            },
            PrivateSwapValidationErrorV1::InvalidPoolHead,
        ),
    ];
    for (mutate, error) in rejected {
        let mut changed = record.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate(&fixture.network_id), Err(error));
    }
    let mut fresh = record.clone();
    fresh.head = fresh.initial_head;
    fresh.validate(&fixture.network_id).expect("a new pool");

    // The structural part needs no network: it accepts the row on any
    // network and refuses a wrong digest or head exactly as the full check.
    record.validate_structure().expect("fixture pool structure");
    let mut foreign = record.clone();
    foreign.owner = fixtures::account(0x72);
    foreign
        .validate_structure()
        .expect("the owner binding is checked with the network only");
    let mut digest = record.clone();
    digest.config_digest = SwapConfigDigestV1::new([1; 32]);
    assert_eq!(
        digest.validate_structure(),
        Err(PrivateSwapValidationErrorV1::InvalidPoolConfig)
    );
    let mut head = record;
    head.initial_head.epoch = 1;
    assert_eq!(
        head.validate_structure(),
        Err(PrivateSwapValidationErrorV1::InvalidPoolHead)
    );
}

// ---------------------------------------------------------------------------
// Intent, role mapping and statement
// ---------------------------------------------------------------------------

#[test]
fn intent_validation() {
    let intent = fixture(BASE_IN, [0, 1]).barrier.manifest.intent;
    intent.validate().expect("fixture intent");
    roundtrip(&intent);

    let mut version = intent.clone();
    version.version = 2;
    assert_eq!(
        version.validate(),
        Err(PrivateSwapValidationErrorV1::UnsupportedVersion { actual: 2 })
    );

    let mut stale_id = intent.clone();
    stale_id.swap.predecessor.epoch += 1;
    assert_eq!(
        stale_id.validate(),
        Err(PrivateSwapValidationErrorV1::BundleIdMismatch)
    );

    let reseal = |mut intent: PricedSettlementIntentV1| {
        intent.bundle_id = intent.computed_bundle_id().expect("bundle id");
        intent
    };
    let term_rejected: [fn(&mut PrivateSwapTermV1); 9] = [
        |term| term.delivering_ordinal = term.paying_ordinal,
        |term| (term.paying_ordinal, term.delivering_ordinal) = (1, 1),
        |term| term.delivering_ordinal = 2,
        |term| term.paying_ordinal = 255,
        |term| term.pool_id = SwapPoolIdV1::new([0; 32]),
        |term| term.config_digest = SwapConfigDigestV1::new([0; 32]),
        |term| term.order_cm = SwapOrderCommitmentV1::new([0; 32]),
        |term| term.predecessor.root = SwapBookRootV1::new([0; 32]),
        |term| term.predecessor.epoch = u64::MAX,
    ];
    for mutate in term_rejected {
        let mut changed = intent.clone();
        mutate(&mut changed.swap);
        assert_eq!(
            reseal(changed).validate(),
            Err(PrivateSwapValidationErrorV1::InvalidSwapTerm)
        );
    }

    // The ordinary rules are the ordinary validator's.
    let mut expired = intent.clone();
    expired.material.expiry_height = expired.material.authority_context_height;
    assert_eq!(
        reseal(expired).validate(),
        Err(PrivateSwapValidationErrorV1::OrdinaryIntent(
            PrivateSettlementValidationError::InvalidExpiry
        ))
    );
    let mut fee = intent.clone();
    fee.public_fee_intent = FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(1));
    assert_eq!(
        reseal(fee).validate(),
        Err(PrivateSwapValidationErrorV1::OrdinaryIntent(
            PrivateSettlementValidationError::FeeIntentDigestMismatch
        ))
    );
    let mut same_dataspace = intent.clone();
    same_dataspace.material.legs[1].route.dataspace_id =
        same_dataspace.material.legs[0].route.dataspace_id;
    assert_eq!(
        reseal(same_dataspace).validate(),
        Err(PrivateSwapValidationErrorV1::OrdinaryIntent(
            PrivateSettlementValidationError::DuplicateDataspace
        ))
    );
    let mut one_leg = intent.clone();
    one_leg.material.legs.truncate(1);
    assert_eq!(
        reseal(one_leg).validate(),
        Err(PrivateSwapValidationErrorV1::OrdinaryIntent(
            PrivateSettlementValidationError::ParticipantCount { count: 1 }
        ))
    );
    // Three legs satisfy the ordinary bounds but not the priced shape.
    let mut three_legs = intent;
    three_legs.material.legs.push(fixtures::leg_material(2));
    assert_eq!(
        reseal(three_legs).validate(),
        Err(PrivateSwapValidationErrorV1::LegCount { count: 3 })
    );
}

#[test]
fn role_mapping_follows_direction_and_ordinals() {
    for (direction, ordinals) in [
        (BASE_IN, [0, 1]),
        (BASE_IN, [1, 0]),
        (QUOTE_IN, [0, 1]),
        (QUOTE_IN, [1, 0]),
    ] {
        let fixture = fixture(direction, ordinals);
        let intent = &fixture.barrier.manifest.intent;
        intent
            .validate_against_config(&fixture.config)
            .expect("fixture roles");
        // The paying leg is the pool of the asset the payer supplies.
        let paying = intent.paying_leg().expect("paying leg");
        let delivering = intent.delivering_leg().expect("delivering leg");
        assert_eq!(usize::from(paying.ordinal), usize::from(ordinals[0]));
        assert_eq!(usize::from(delivering.ordinal), usize::from(ordinals[1]));
        let input = fixture.config.input_binding(direction);
        let output = fixture.config.output_binding(direction);
        assert_eq!(
            (
                paying.route,
                paying.pool_id,
                paying.asset_binding_commitment
            ),
            (
                input.route,
                input.note_pool_id,
                input.asset_binding_commitment
            )
        );
        assert_eq!(
            (
                delivering.route,
                delivering.pool_id,
                delivering.asset_binding_commitment
            ),
            (
                output.route,
                output.note_pool_id,
                output.asset_binding_commitment
            )
        );

        let invalid = Err(PrivateSwapValidationErrorV1::InvalidSwapTerm);
        let reseal = |mut intent: PricedSettlementIntentV1| {
            intent.bundle_id = intent.computed_bundle_id().expect("bundle id");
            intent
        };
        // Reversed ordinals against the same pool.
        let mut reversed = intent.clone();
        core::mem::swap(
            &mut reversed.swap.paying_ordinal,
            &mut reversed.swap.delivering_ordinal,
        );
        let reversed = reseal(reversed);
        reversed.validate().expect("the term alone is well formed");
        assert_eq!(reversed.validate_against_config(&fixture.config), invalid);
        // The other direction against the same pool.
        let mut flipped = intent.clone();
        flipped.swap.direction = match direction {
            BASE_IN => QUOTE_IN,
            QUOTE_IN => BASE_IN,
        };
        assert_eq!(
            reseal(flipped).validate_against_config(&fixture.config),
            invalid
        );
        // Another pool, another configuration, another asset.
        let mut other_pool = fixture.config;
        other_pool.pool_id = SwapPoolIdV1::new([0x66; 32]);
        assert_eq!(intent.validate_against_config(&other_pool), invalid);
        let mut other_fee = fixture.config;
        other_fee.fee_pips += 1;
        assert_eq!(intent.validate_against_config(&other_fee), invalid);
        let mut other_asset = intent.clone();
        other_asset.material.legs[0].asset_binding_commitment = Hash::new([0x67]);
        assert_eq!(
            reseal(other_asset).validate_against_config(&fixture.config),
            invalid
        );
        let mut other_note_pool = intent.clone();
        other_note_pool.material.legs[1].pool_id = PrivacyPoolIdV1::new([0x68; 32]);
        assert_eq!(
            reseal(other_note_pool).validate_against_config(&fixture.config),
            invalid
        );
        let mut other_route = intent.clone();
        other_route.material.legs[0].route.lane_incarnation = Hash::new([0x69]);
        assert_eq!(
            reseal(other_route).validate_against_config(&fixture.config),
            invalid
        );
    }
}

#[test]
fn swap_statement_must_price_exactly_its_intent() {
    for (direction, ordinals) in [(BASE_IN, [0, 1]), (QUOTE_IN, [1, 0])] {
        let fixture = fixture(direction, ordinals);
        let manifest = &fixture.barrier.manifest;
        let statement = manifest.swap_statement;
        statement
            .validate_against_intent(&manifest.intent)
            .expect("fixture statement");
        assert_eq!(statement.visit_count(), Some(3));
        assert_eq!(
            statement.successor(),
            Some(SwapPoolHeadV1 {
                epoch: 5,
                active_rank: statement.new_active_rank,
                root: statement.new_root,
            })
        );
        roundtrip(&statement);

        let invalid = Err(PrivateSwapValidationErrorV1::InvalidSwapStatement);
        let rejected: [fn(&mut LedgerSwapStatementV1); 19] = [
            |statement| statement.protocol = 2,
            |statement| statement.profile = *b"APX2",
            |statement| {
                statement.network_id = NetworkId::from_genesis_hash(
                    HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new([2])),
                );
            },
            |statement| statement.pool_id = SwapPoolIdV1::new([0x66; 32]),
            |statement| statement.config_digest = SwapConfigDigestV1::new([0x66; 32]),
            |statement| {
                statement.direction = match statement.direction {
                    BASE_IN => QUOTE_IN,
                    QUOTE_IN => BASE_IN,
                };
            },
            |statement| statement.old.epoch += 1,
            |statement| statement.old.active_rank += 1,
            |statement| statement.old.root = SwapBookRootV1::new([0x66; 32]),
            |statement| statement.order_cm = SwapOrderCommitmentV1::new([0x66; 32]),
            |statement| statement.intent_digest = Hash::new([0x66]),
            |statement| statement.expiry_height += 1,
            |statement| statement.expiry_height -= 1,
            |statement| statement.new_root = SwapBookRootV1::new([0; 32]),
            |statement| statement.paying.commitment = PrivacyCommitmentV1::new([0; 32]),
            |statement| statement.delivering.commitment = PrivacyCommitmentV1::new([0; 32]),
            |statement| statement.delivering.commitment = statement.paying.commitment,
            // One step against the direction.
            |statement| {
                statement.new_active_rank = match statement.direction {
                    BASE_IN => statement.old.active_rank + 1,
                    QUOTE_IN => statement.old.active_rank - 1,
                };
            },
            // The ordinary intent's binding is not the priced one.
            |statement| statement.intent_digest = Hash::prehashed([0; 32]),
        ];
        for mutate in rejected {
            let mut changed = statement;
            mutate(&mut changed);
            assert_eq!(changed.validate_against_intent(&manifest.intent), invalid);
        }

        // The configured visit bound and the book size are the pool's.
        manifest
            .validate_against_config(&fixture.config)
            .expect("fixture manifest");
        let step = |rank: u32, visits_minus_one: u32| match direction {
            BASE_IN => rank - visits_minus_one,
            QUOTE_IN => rank + visits_minus_one,
        };
        let mut four_visits = manifest.clone();
        four_visits.swap_statement.new_active_rank = step(10, 3);
        four_visits
            .validate_against_config(&fixture.config)
            .expect("four visits are the bound");
        let mut five_visits = manifest.clone();
        five_visits.swap_statement.new_active_rank = step(10, 4);
        five_visits.validate().expect("the bound is the pool's");
        assert_eq!(
            five_visits.validate_against_config(&fixture.config),
            invalid
        );
        let mut tighter_pool = fixture.config;
        tighter_pool.max_visits = 2;
        let mut for_tighter_pool = manifest.clone();
        for_tighter_pool.intent.swap.config_digest = tighter_pool.digest();
        for_tighter_pool.intent.bundle_id = for_tighter_pool
            .intent
            .computed_bundle_id()
            .expect("bundle id");
        for_tighter_pool.swap_statement.config_digest = tighter_pool.digest();
        for_tighter_pool.swap_statement.intent_digest = for_tighter_pool
            .intent
            .proof_binding_digest()
            .expect("binding");
        for_tighter_pool.validate().expect("well formed");
        assert_eq!(
            for_tighter_pool.validate_against_config(&tighter_pool),
            invalid
        );
    }
}

#[test]
fn manifest_validation() {
    let fixture = fixture(BASE_IN, [1, 0]);
    let manifest = &fixture.barrier.manifest;
    manifest.validate().expect("fixture manifest");
    roundtrip(manifest);
    assert_eq!(manifest.routes(), [fixtures::route(1), fixtures::route(2)]);

    let invalid = Err(PrivateSwapValidationErrorV1::InvalidManifest);
    let rejected: [fn(&mut PricedPrivateSettlementV1); 13] = [
        |manifest| manifest.legs[0].ordinal = 1,
        |manifest| manifest.legs[1].route = fixtures::route(3),
        |manifest| manifest.legs[0].pool_id = PrivacyPoolIdV1::new([9; 32]),
        |manifest| manifest.legs[1].asset_binding_commitment = Hash::new([9]),
        |manifest| manifest.legs[0].audit_policy_digest = Hash::new([9]),
        |manifest| manifest.legs[0].payload_digest = Hash::prehashed([0; 32]),
        |manifest| manifest.legs[1].availability_certificate_digest = Hash::prehashed([0; 32]),
        |manifest| manifest.legs[1].delta_digest = Hash::prehashed([0; 32]),
        |manifest| manifest.leg_statement_digests[0] = Hash::prehashed([0; 32]),
        |manifest| manifest.swap_statement_digest = SwapStatementDigestV1::new([0; 48]),
        |manifest| manifest.swap_proof_digest = SwapProofDigestV1::new([0; 32]),
        |manifest| manifest.shared_evidence_digest = Hash::prehashed([0; 32]),
        |manifest| manifest.legs.swap(0, 1),
    ];
    for mutate in rejected {
        let mut changed = manifest.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate(), invalid);
    }
    let mut statement = manifest.clone();
    statement.swap_statement.expiry_height += 1;
    assert_eq!(
        statement.validate(),
        Err(PrivateSwapValidationErrorV1::InvalidSwapStatement)
    );
    let mut intent = manifest.clone();
    intent.intent.version = 9;
    assert_eq!(
        intent.validate(),
        Err(PrivateSwapValidationErrorV1::UnsupportedVersion { actual: 9 })
    );
    // The manifest digest covers every field, the statement digest included.
    let digest = manifest.manifest_digest().expect("M");
    let mut other = manifest.clone();
    other.swap_statement_digest = SwapStatementDigestV1::new([0x49; 48]);
    assert_ne!(other.manifest_digest().expect("M"), digest);
}

// ---------------------------------------------------------------------------
// Authority catalog
// ---------------------------------------------------------------------------

#[test]
fn authority_catalog_rules() {
    let routes = [fixtures::route(1), fixtures::route(2)];
    let shared = priced_authority_catalog_from_leg_authorities_v1(
        &routes,
        &[
            fixtures::authority(routes[0], 0xB0),
            fixtures::authority(routes[1], 0xB0),
        ],
    )
    .expect("one committee serves both routes");
    assert_eq!(shared.rosters.len(), 1);
    assert_eq!(shared.leg_roster_indices, vec![0, 0]);
    validate_priced_authority_catalog_v1(&shared).expect("deduplicated catalog");

    let distinct = priced_authority_catalog_from_leg_authorities_v1(
        &routes,
        &[
            fixtures::authority(routes[0], 0xB0),
            fixtures::authority(routes[1], 0xC0),
        ],
    )
    .expect("two committees");
    assert_eq!(distinct.rosters.len(), 2);
    assert_eq!(distinct.leg_roster_indices, vec![0, 1]);
    validate_priced_authority_catalog_v1(&distinct).expect("two-roster catalog");

    // Each slot resolves to its roster bound to its own route.
    for (index, route) in routes.iter().enumerate() {
        let authority = priced_authority_for_leg_v1(&distinct, &routes, index).expect("authority");
        assert_eq!(authority.route, *route);
        assert_eq!(
            authority.roster(),
            distinct.rosters[usize::from(distinct.leg_roster_indices[index])]
        );
        authority.validate().expect("resolved authority");
    }
    let invalid = PrivateSwapValidationErrorV1::InvalidAuthorityCatalog;
    assert_eq!(
        priced_authority_for_leg_v1(&distinct, &routes, 2),
        Err(invalid)
    );

    let rejected: [fn(&mut PrivateSettlementAuthorityCatalogV1); 8] = [
        // Non-canonical first-use order.
        |catalog| catalog.leg_roster_indices = vec![1, 0],
        // A roster nobody uses.
        |catalog| catalog.leg_roster_indices = vec![0, 0],
        // A reference outside the catalog.
        |catalog| catalog.leg_roster_indices = vec![0, 2],
        // One slot per leg.
        |catalog| catalog.leg_roster_indices = vec![0],
        |catalog| catalog.leg_roster_indices = vec![0, 1, 1],
        // The same committee twice.
        |catalog| catalog.rosters[1] = catalog.rosters[0].clone(),
        // A malformed roster.
        |catalog| {
            catalog.rosters[1].validators.pop();
        },
        |catalog| catalog.rosters.clear(),
    ];
    for mutate in rejected {
        let mut changed = distinct.clone();
        mutate(&mut changed);
        assert_eq!(validate_priced_authority_catalog_v1(&changed), Err(invalid));
    }
    let mut dangling = distinct.clone();
    dangling.leg_roster_indices = vec![0, 2];
    assert_eq!(
        priced_authority_for_leg_v1(&dangling, &routes, 1),
        Err(invalid)
    );

    // Construction refuses a foreign route and conflicting roster material.
    assert_eq!(
        priced_authority_catalog_from_leg_authorities_v1(
            &routes,
            &[
                fixtures::authority(routes[1], 0xB0),
                fixtures::authority(routes[1], 0xB0),
            ],
        ),
        Err(invalid)
    );
    let mut conflicting = fixtures::authority(routes[1], 0xB0);
    conflicting.validator_pops[0][0] ^= 1;
    assert_eq!(
        priced_authority_catalog_from_leg_authorities_v1(
            &routes,
            &[fixtures::authority(routes[0], 0xB0), conflicting],
        ),
        Err(invalid)
    );
}

// ---------------------------------------------------------------------------
// Certificates, barrier and terminal records
// ---------------------------------------------------------------------------

#[test]
fn phase_certificate_and_vote_shape() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let prepare = &fixture.barrier.prepares[0];
    let commit = &fixture.commits[1];
    prepare.validate_shape().expect("Prepare certificate");
    commit.validate_shape().expect("Commit certificate");
    roundtrip(prepare);
    roundtrip(commit);
    // The Commit body carries the prepared-bundle digest; Prepare carries none.
    assert_eq!(prepare.body.prepared_bundle_digest, None);
    assert_eq!(
        commit.body.prepared_bundle_digest,
        Some(fixture.barrier.prepared_bundle_digest)
    );
    let json = norito::json::to_value(&prepare.body).expect("JSON body");
    assert_eq!(
        json.get("prepared_bundle_digest"),
        Some(&norito::json::Value::Null)
    );

    let invalid = Err(PrivateSwapValidationErrorV1::InvalidPhaseCertificate);
    let rejected: [fn(&mut PricedPhaseCertificateV1); 11] = [
        |certificate| certificate.signers_bitmap = 0b0011,
        |certificate| certificate.signers_bitmap = 0b1111,
        |certificate| certificate.signers_bitmap = 0b1_0110,
        |certificate| certificate.signers_bitmap = 0,
        |certificate| certificate.authority_catalog_index ^= 1,
        |certificate| certificate.body.prepared_bundle_digest = None,
        |certificate| certificate.body.prepared_bundle_digest = Some(Hash::prehashed([0; 32])),
        |certificate| certificate.body.phase = PrivateSettlementPhaseV1::Prepare,
        |certificate| certificate.body.manifest_digest = Hash::prehashed([0; 32]),
        |certificate| certificate.body.swap_statement_digest = SwapStatementDigestV1::new([0; 48]),
        |certificate| certificate.body.bundle_id = PricedBundleIdV1(Hash::prehashed([0; 32])),
    ];
    for mutate in rejected {
        let mut changed = commit.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate_shape(), invalid);
    }
    let mut prepare_with_digest = prepare.clone();
    prepare_with_digest.body.prepared_bundle_digest = Some(Hash::new([1]));
    assert_eq!(prepare_with_digest.validate_shape(), invalid);

    let signer = fixtures::authority(fixtures::route(1), 0xB0).validators[0].clone();
    let vote = PricedPhaseVoteV1 {
        body: commit.body,
        signer,
        signature: PrivateSettlementMemberSignatureV1::BlsNormal(
            [0xA3; PRIVATE_SETTLEMENT_BLS_BYTES_V1].into(),
        ),
    };
    vote.validate_shape().expect("vote");
    roundtrip(&vote);
    let mut other_suite = vote.clone();
    other_suite.signature = fixtures::mldsa_member_signature(0xA3);
    assert_eq!(
        other_suite.validate_shape(),
        Err(PrivateSwapValidationErrorV1::InvalidPhaseVote)
    );
    let mut wrong_phase = vote;
    wrong_phase.body.phase = PrivateSettlementPhaseV1::Prepare;
    assert_eq!(
        wrong_phase.validate_shape(),
        Err(PrivateSwapValidationErrorV1::InvalidPhaseVote)
    );
}

#[test]
fn ml_dsa_members_sign_real_priced_phase_bodies_under_the_priced_purpose() {
    use iroha_crypto::mldsa_settlement::{PURPOSES, is_settlement_preimage};

    let fixture = fixture(BASE_IN, [0, 1]);
    let key = iroha_crypto::KeyPair::from_seed(vec![0x62; 32], iroha_crypto::Algorithm::MlDsa);
    for phase in [
        PrivateSettlementPhaseV1::Prepare,
        PrivateSettlementPhaseV1::Commit,
    ] {
        let body = fixture
            .barrier
            .expected_phase_body(1, phase)
            .expect("phase body");
        let preimage = body.signature_preimage().expect("preimage");
        assert!(preimage.starts_with(PURPOSES[4]));
        assert!(is_settlement_preimage(&preimage));
        let signature = PrivateSettlementMemberSignatureV1::sign(&key, &preimage).expect("sign");
        signature
            .verify(key.public_key(), &preimage)
            .expect("verifies");
        let mut longer = preimage;
        longer.push(0);
        assert!(PrivateSettlementMemberSignatureV1::sign(&key, &longer).is_err());
    }
}

#[test]
fn phase_body_constructor_ties_phase_to_prepared_digest() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let barrier = &fixture.barrier;
    let invalid = Err(PrivateSwapValidationErrorV1::InvalidPhaseCertificate);
    assert_eq!(
        priced_phase_body_v1(
            &barrier.manifest,
            &barrier.authorities,
            0,
            PrivateSettlementPhaseV1::Prepare,
            Some(barrier.prepared_bundle_digest),
        ),
        invalid
    );
    assert_eq!(
        priced_phase_body_v1(
            &barrier.manifest,
            &barrier.authorities,
            0,
            PrivateSettlementPhaseV1::Commit,
            None,
        ),
        invalid
    );
    assert_eq!(
        priced_phase_body_v1(
            &barrier.manifest,
            &barrier.authorities,
            2,
            PrivateSettlementPhaseV1::Prepare,
            None,
        ),
        invalid
    );
    for index in 0..2 {
        let body = barrier
            .expected_phase_body(index, PrivateSettlementPhaseV1::Commit)
            .expect("Commit body");
        let leg = &barrier.manifest.legs[index];
        let authority = barrier.authority_for_leg(index).expect("authority");
        assert_eq!(
            body,
            PricedPhaseBodyV1 {
                network_id: fixture.network_id,
                bundle_id: barrier.manifest.intent.bundle_id,
                manifest_digest: barrier.manifest.manifest_digest().expect("M"),
                swap_statement_digest: barrier.manifest.swap_statement_digest,
                leg_ordinal: leg.ordinal,
                route: leg.route,
                delta_digest: leg.delta_digest,
                authority_digest: authority.digest().expect("authority digest"),
                authority_context_height: 10,
                expiry_height: 100,
                phase: PrivateSettlementPhaseV1::Commit,
                prepared_bundle_digest: Some(barrier.prepared_bundle_digest),
            }
        );
        // Both committees certify the same swap statement digest.
        assert_eq!(
            body.swap_statement_digest,
            fixture.commits[1 - index].body.swap_statement_digest
        );
    }
}

#[test]
fn barrier_validation_accepts_every_role_layout() {
    for (direction, ordinals) in [
        (BASE_IN, [0, 1]),
        (BASE_IN, [1, 0]),
        (QUOTE_IN, [0, 1]),
        (QUOTE_IN, [1, 0]),
    ] {
        let fixture = fixture(direction, ordinals);
        fixture.barrier.validate_shape().expect("fixture barrier");
        fixture
            .barrier
            .manifest
            .validate_against_config(&fixture.config)
            .expect("fixture manifest against its pool");
        roundtrip(&fixture.barrier);
        // The statement's slots are the slot-zero outputs of the role legs.
        let statement = &fixture.barrier.manifest.swap_statement;
        assert_eq!(
            statement.paying.commitment,
            fixture.barrier.deltas[usize::from(ordinals[0])].output_commitments[0]
        );
        assert_eq!(
            statement.delivering.commitment,
            fixture.barrier.deltas[usize::from(ordinals[1])].output_commitments[0]
        );
        let bytes = fixture.barrier.canonical_bytes_len().expect("frame length");
        assert!(bytes <= PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1);
    }
}

#[test]
fn priced_barrier_rejects_account_funding_even_when_resealed() {
    for index in 0..2 {
        let mut barrier = fixture(BASE_IN, [0, 1]).barrier;
        barrier.deltas[index].account_batch_digest = Some(Hash::new(b"public payout plan"));
        barrier.deltas[index]
            .validate_public_shape()
            .expect("a well-formed account delta");
        reseal_intent(&mut barrier);
        assert_eq!(
            barrier.validate_shape(),
            Err(PrivateSwapValidationErrorV1::InvalidPrepareBarrier)
        );
    }
}

#[test]
fn barrier_validation_rejects_each_misalignment() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let barrier = &fixture.barrier;
    let invalid = PrivateSwapValidationErrorV1::InvalidPrepareBarrier;

    // Content mutations, resealed: the certificates and the prepared digest
    // follow the mutated content, so the named field is what is refused.
    let resealed: [(&str, fn(&mut PricedPrepareBarrierV1)); 8] = [
        ("delta owned by another bundle", |barrier| {
            barrier.deltas[0].bundle_id = Hash::new([0x90]);
            barrier.manifest.legs[0].delta_digest =
                barrier.deltas[0].digest().expect("delta digest");
        }),
        ("delta statement differs from the manifest", |barrier| {
            barrier.deltas[1].statement_digest = Hash::new([0x91]);
            barrier.manifest.legs[1].delta_digest =
                barrier.deltas[1].digest().expect("delta digest");
        }),
        ("delta differs from the certified digest", |barrier| {
            barrier.deltas[0].audit_key_epoch += 1;
        }),
        ("delta of the other leg", |barrier| {
            barrier.deltas.swap(0, 1)
        }),
        ("delta with a malformed public shape", |barrier| {
            barrier.deltas[0].anchor_epoch = 0;
            barrier.manifest.legs[0].delta_digest =
                barrier.deltas[0].digest().expect("delta digest");
        }),
        (
            "paying slot is not slot zero of the paying leg",
            |barrier| {
                barrier.manifest.swap_statement.paying.commitment =
                    barrier.deltas[0].output_commitments[1];
            },
        ),
        ("delivering slot belongs to the paying leg", |barrier| {
            barrier.manifest.swap_statement.delivering.commitment =
                barrier.deltas[0].output_commitments[2];
        }),
        ("recipient reused across legs", |barrier| {
            barrier.deltas[1].encrypted_outputs[2].recipient =
                barrier.deltas[0].encrypted_outputs[0].recipient;
            barrier.manifest.legs[1].delta_digest =
                barrier.deltas[1].digest().expect("delta digest");
        }),
    ];
    for (name, mutate) in resealed {
        let mut changed = barrier.clone();
        mutate(&mut changed);
        reseal(&mut changed);
        assert_eq!(changed.validate_shape(), Err(invalid), "{name}");
    }

    // Certificate mutations: only the prepared digest is recomputed.
    let certificates: [(&str, fn(&mut PricedPrepareBarrierV1)); 4] = [
        ("Prepare certified with a short quorum", |barrier| {
            barrier.prepares[1].signers_bitmap = 0b0101;
        }),
        (
            "Prepare quorum signature in another suite than its roster",
            |barrier| {
                barrier.prepares[0].quorum_signature = fixtures::mldsa_quorum_signature(0xC4);
            },
        ),
        ("Prepare certificate in the wrong slot", |barrier| {
            barrier.prepares.swap(0, 1);
        }),
        ("Prepare catalog index of the other leg", |barrier| {
            barrier.prepares[0].authority_catalog_index = 1;
        }),
    ];
    for (name, mutate) in certificates {
        let mut changed = barrier.clone();
        mutate(&mut changed);
        changed.prepared_bundle_digest = changed
            .computed_prepared_bundle_digest()
            .expect("prepared digest");
        assert_eq!(changed.validate_shape(), Err(invalid), "{name}");
    }
    let mut reserved_digest = barrier.clone();
    reserved_digest.prepared_bundle_digest = Hash::prehashed([0; 32]);
    assert_eq!(reserved_digest.validate_shape(), Err(invalid));

    // Stale certificates: the body no longer matches the reconstructed one.
    let stale: [(&str, fn(&mut PricedPrepareBarrierV1)); 5] = [
        ("body for another expiry", |barrier| {
            barrier.prepares[0].body.expiry_height += 1;
        }),
        ("body for another swap statement digest", |barrier| {
            barrier.prepares[1].body.swap_statement_digest = SwapStatementDigestV1::new([0x55; 48]);
        }),
        ("body for another authority", |barrier| {
            barrier.prepares[1].body.authority_digest = Hash::new([0x56]);
        }),
        ("Commit body in a Prepare slot", |barrier| {
            barrier.prepares[0].body.phase = PrivateSettlementPhaseV1::Commit;
            barrier.prepares[0].body.prepared_bundle_digest = Some(Hash::new([0x57]));
        }),
        ("manifest changed after certification", |barrier| {
            barrier.manifest.shared_evidence_digest = Hash::new([0x58]);
        }),
    ];
    for (name, mutate) in stale {
        let mut changed = barrier.clone();
        mutate(&mut changed);
        changed.prepared_bundle_digest = changed
            .computed_prepared_bundle_digest()
            .expect("prepared digest");
        assert_eq!(changed.validate_shape(), Err(invalid), "{name}");
    }

    // A stale prepared digest.
    let mut stale_digest = barrier.clone();
    stale_digest.prepared_bundle_digest = Hash::new([0x59]);
    assert_eq!(stale_digest.validate_shape(), Err(invalid));

    let mut version = barrier.clone();
    version.version = 2;
    assert_eq!(
        version.validate_shape(),
        Err(PrivateSwapValidationErrorV1::UnsupportedVersion { actual: 2 })
    );
    let mut catalog = barrier.clone();
    catalog.authorities.leg_roster_indices = vec![0, 1];
    reseal(&mut catalog);
    assert_eq!(
        catalog.validate_shape(),
        Err(PrivateSwapValidationErrorV1::InvalidAuthorityCatalog)
    );
    let mut manifest = barrier.clone();
    manifest.manifest.legs[0].payload_digest = Hash::prehashed([0; 32]);
    reseal(&mut manifest);
    assert_eq!(
        manifest.validate_shape(),
        Err(PrivateSwapValidationErrorV1::InvalidManifest)
    );
    // The ordinary identifier cannot own a priced delta, even resealed.
    let mut ordinary_owner = barrier.clone();
    reseal_intent(&mut ordinary_owner);
    ordinary_owner
        .validate_shape()
        .expect("resealing is neutral");
    let ordinary_id = PrivateSettlementProofIntentV1::new(
        barrier.manifest.intent.material.network_id,
        10,
        100,
        barrier.manifest.intent.material.sponsor().clone(),
        barrier
            .manifest
            .intent
            .material
            .sponsor_policy()
            .expect("bound sponsor")
            .cloned(),
        barrier.manifest.intent.public_fee_intent.clone(),
        barrier
            .manifest
            .intent
            .material
            .reimbursement_terms_commitment,
        0,
        barrier.manifest.intent.material.legs.clone(),
    )
    .expect("ordinary intent")
    .bundle_id;
    for (leg, delta) in ordinary_owner
        .manifest
        .legs
        .iter_mut()
        .zip(&mut ordinary_owner.deltas)
    {
        delta.bundle_id = ordinary_id;
        leg.delta_digest = delta.digest().expect("delta digest");
    }
    reseal(&mut ordinary_owner);
    assert_eq!(ordinary_owner.validate_shape(), Err(invalid));

    // Assembly refuses what validation refuses.
    let mut parts = barrier.clone();
    parts.deltas[0].audit_key_epoch += 1;
    assert_eq!(
        PricedPrepareBarrierV1::new(
            parts.manifest,
            parts.authorities,
            parts.deltas,
            parts.prepares
        ),
        Err(invalid)
    );
}

#[test]
fn commit_certificate_must_be_the_expected_commit_of_its_leg() {
    let fixture = fixture(QUOTE_IN, [0, 1]);
    let barrier = &fixture.barrier;
    assert_eq!(
        barrier.validate_commit_certificate(&fixture.commits[0]),
        Ok(0)
    );
    assert_eq!(
        barrier.validate_commit_certificate(&fixture.commits[1]),
        Ok(1)
    );
    // Another valid quorum encoding of the same body is also the expected Commit.
    let mut other_quorum = fixture.commits[0].clone();
    other_quorum.signers_bitmap = 0b1101;
    assert_eq!(barrier.validate_commit_certificate(&other_quorum), Ok(0));

    let invalid = Err(PrivateSwapValidationErrorV1::InvalidPhaseCertificate);
    let rejected: [fn(&mut PricedPhaseCertificateV1); 9] = [
        |certificate| certificate.body.prepared_bundle_digest = Some(Hash::new([0x60])),
        |certificate| certificate.body.manifest_digest = Hash::new([0x61]),
        |certificate| {
            certificate.body.swap_statement_digest = SwapStatementDigestV1::new([0x62; 48])
        },
        |certificate| certificate.body.delta_digest = Hash::new([0x63]),
        |certificate| certificate.body.authority_digest = Hash::new([0x64]),
        |certificate| certificate.body.expiry_height += 1,
        |certificate| certificate.body.route = fixtures::route(2),
        |certificate| {
            certificate.body.leg_ordinal = 1;
            certificate.authority_catalog_index = 1;
        },
        |certificate| {
            certificate.body.leg_ordinal = 2;
            certificate.authority_catalog_index = 2;
        },
    ];
    for mutate in rejected {
        let mut changed = fixture.commits[0].clone();
        mutate(&mut changed);
        assert_eq!(barrier.validate_commit_certificate(&changed), invalid);
    }
    // A Prepare certificate is not a Commit certificate.
    assert_eq!(
        barrier.validate_commit_certificate(&barrier.prepares[0]),
        invalid
    );
    // A Commit of another registration is not this bundle's.
    let other = fixtures::fixture(BASE_IN, [0, 1]);
    assert_eq!(
        barrier.validate_commit_certificate(&other.commits[0]),
        invalid
    );
}

#[test]
fn receipt_validation_accepts_both_recording_orders() {
    let fixture = fixture(BASE_IN, [0, 1]);
    for recorded_at in [
        [position(21, 0), position(22, 5)],
        [position(22, 5), position(21, 0)],
        // Same block, either transaction order.
        [position(20, 4), position(20, 9)],
        [position(20, 9), position(20, 4)],
        // The expiry height itself still completes.
        [position(21, 0), position(100, 7)],
        [position(100, 7), position(100, 2)],
    ] {
        let receipt = fixture.receipt(recorded_at);
        receipt.validate_shape().expect("receipt");
        assert_eq!(receipt.finalized_at, recorded_at[0].max(recorded_at[1]));
        assert_eq!(
            receipt.successor,
            SwapPoolHeadV1 {
                epoch: fixture.predecessor.epoch + 1,
                active_rank: 8,
                root: SwapBookRootV1::new([0x22; 32]),
            }
        );
        roundtrip(&receipt);
        assert!(
            receipt.canonical_bytes_len().expect("frame length")
                <= PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1
        );
    }
    // The two recording orders are different receipts with different digests.
    let first = fixture.receipt([position(21, 0), position(22, 5)]);
    let second = fixture.receipt([position(22, 5), position(21, 0)]);
    assert_ne!(first.digest().expect("R"), second.digest().expect("R"));
    assert_eq!(first.finalized_at, second.finalized_at);
}

#[test]
fn receipt_validation_rejects_bad_positions_and_bindings() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let receipt = fixture.receipt([position(21, 0), position(22, 5)]);
    let commit_record = Err(PrivateSwapValidationErrorV1::InvalidCommitRecord);
    let invalid = Err(PrivateSwapValidationErrorV1::InvalidReceipt);

    let bad_records: [fn(&mut PricedSettlementReceiptV1); 7] = [
        // Recorded at or before the registering transaction.
        |receipt| receipt.commits[0].recorded_at = position(20, 3),
        |receipt| receipt.commits[1].recorded_at = position(20, 2),
        |receipt| receipt.commits[0].recorded_at = position(19, 9),
        // Recorded after expiry.
        |receipt| {
            receipt.commits[1].recorded_at = position(101, 0);
            receipt.finalized_at = position(101, 0);
        },
        // Certificates in the wrong slots.
        |receipt| receipt.commits.swap(0, 1),
        // A Prepare certificate in a Commit slot.
        |receipt| receipt.commits[0].certificate = receipt.barrier.prepares[0].clone(),
        // A Commit for another prepared digest.
        |receipt| {
            receipt.commits[1].certificate.body.prepared_bundle_digest = Some(Hash::new([0x70]));
        },
    ];
    for mutate in bad_records {
        let mut changed = receipt.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate_shape(), commit_record);
    }

    let bad_receipts: [fn(&mut PricedSettlementReceiptV1); 9] = [
        // Registered after expiry or before the authority context.
        |receipt| receipt.registered_at = position(101, 0),
        |receipt| receipt.registered_at = position(9, 0),
        // Two certificates cannot be recorded by one transaction.
        |receipt| {
            receipt.commits[1].recorded_at = receipt.commits[0].recorded_at;
            receipt.finalized_at = receipt.commits[0].recorded_at;
        },
        // Finalization is the later record.
        |receipt| receipt.finalized_at = receipt.commits[0].recorded_at,
        |receipt| receipt.finalized_at = position(23, 0),
        // The successor is the certified transition.
        |receipt| receipt.successor.epoch += 1,
        |receipt| receipt.successor.active_rank += 1,
        |receipt| receipt.successor.root = SwapBookRootV1::new([0x71; 32]),
        |receipt| receipt.note_policy_revisions[1] = Hash::prehashed([0; 32]),
    ];
    for mutate in bad_receipts {
        let mut changed = receipt.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate_shape(), invalid);
    }

    let mut version = receipt.clone();
    version.version = 2;
    assert_eq!(
        version.validate_shape(),
        Err(PrivateSwapValidationErrorV1::UnsupportedVersion { actual: 2 })
    );
    let mut barrier = receipt;
    barrier.barrier.prepared_bundle_digest = Hash::new([0x72]);
    assert_eq!(
        barrier.validate_shape(),
        Err(PrivateSwapValidationErrorV1::InvalidPrepareBarrier)
    );
}

#[test]
fn registration_validation() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let registration = fixture.registration();
    registration.validate_shape().expect("fresh registration");
    roundtrip(&registration);
    assert!(registration.completion_capture.is_valid());
    assert_eq!(
        registration
            .completion_capture
            .max_continuation_transaction_bytes,
        PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1
    );

    // Either leg may be the first recorded one, up to and at the expiry height.
    for (ordinal, recorded_at) in [
        (0, position(20, 4)),
        (1, position(20, 4)),
        (0, position(100, 0)),
        (1, position(57, 1)),
    ] {
        let mut one = registration.clone();
        one.recorded[ordinal] = Some(fixture.commit_record(ordinal, recorded_at));
        one.validate_shape().expect("one recorded Commit");
        roundtrip(&one);
    }
    // Registration at the expiry height is admitted.
    let mut at_expiry = registration.clone();
    at_expiry.registered_at = position(100, 0);
    at_expiry.validate_shape().expect("registered at expiry");

    let invalid = Err(PrivateSwapValidationErrorV1::InvalidRegistration);
    let commit0 = fixture.commit_record(0, position(21, 0));
    let commit1 = fixture.commit_record(1, position(22, 0));
    let rejected: [&dyn Fn(&mut PricedRegistrationV1); 9] = [
        // A live row never holds both certificates.
        &|registration| {
            registration.recorded = [Some(commit0.clone()), Some(commit1.clone())];
        },
        // A certificate in the other leg's slot.
        &|registration| registration.recorded[1] = Some(commit0.clone()),
        // Recorded by the registering transaction, or earlier.
        &|registration| {
            registration.recorded[0] = Some(fixture.commit_record(0, position(20, 3)));
        },
        // Recorded after expiry.
        &|registration| {
            registration.recorded[0] = Some(fixture.commit_record(0, position(101, 0)));
        },
        &|registration| registration.registered_at = position(101, 0),
        &|registration| registration.registered_at = position(9, 9),
        &|registration| registration.completion_capture.version = 2,
        &|registration| {
            registration
                .completion_capture
                .max_continuation_transaction_bytes += 1;
        },
        &|registration| registration.note_policy_revisions[0] = Hash::prehashed([0; 32]),
    ];
    for mutate in rejected {
        let mut changed = registration.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate_shape(), invalid);
    }
    let mut barrier = registration;
    barrier.barrier.version = 3;
    assert_eq!(
        barrier.validate_shape(),
        Err(PrivateSwapValidationErrorV1::UnsupportedVersion { actual: 3 })
    );
}

#[test]
fn release_validation_requires_a_height_after_expiry() {
    let fixture = fixture(QUOTE_IN, [1, 0]);
    let release = fixture.release();
    release
        .validate_shape()
        .expect("release with one recorded Commit");
    roundtrip(&release);
    let mut none_recorded = release.clone();
    none_recorded.recorded = [None, None];
    none_recorded
        .validate_shape()
        .expect("release with no Commit");

    let invalid = Err(PrivateSwapValidationErrorV1::InvalidRelease);
    let commit0 = fixture.commit_record(0, position(31, 0));
    let rejected: [&dyn Fn(&mut PricedSettlementReleaseV1); 7] = [
        // The expiry height itself still belongs to completion.
        &|release| release.released_at = position(100, 9),
        &|release| release.released_at = position(99, 0),
        // Both certificates recorded means the settlement completed.
        &|release| release.recorded[0] = Some(commit0.clone()),
        // A certificate recorded after expiry was never accepted.
        &|release| {
            release.recorded[1] = Some(fixture.commit_record(1, position(101, 0)));
        },
        &|release| release.recorded = [Some(fixture.commit_record(1, position(30, 0))), None],
        &|release| release.registered_at = position(101, 0),
        &|release| release.note_policy_revisions[0] = Hash::prehashed([0; 32]),
    ];
    for mutate in rejected {
        let mut changed = release.clone();
        mutate(&mut changed);
        assert_eq!(changed.validate_shape(), invalid);
    }
    let mut version = release;
    version.version = 0;
    assert_eq!(
        version.validate_shape(),
        Err(PrivateSwapValidationErrorV1::UnsupportedVersion { actual: 0 })
    );
}

// ---------------------------------------------------------------------------
// Storage rows, events and codecs
// ---------------------------------------------------------------------------

#[test]
fn bundle_state_rows_roundtrip_and_report_their_barrier() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let states = [
        PricedBundleStateV1::Registered(fixture.registration()),
        PricedBundleStateV1::Completed(fixture.receipt([position(21, 0), position(22, 5)])),
        PricedBundleStateV1::Released(fixture.release()),
    ];
    for (state, terminal) in states.iter().zip([false, true, true]) {
        roundtrip(state);
        assert_eq!(state.barrier(), &fixture.barrier);
        assert_eq!(state.is_terminal(), terminal);
    }
}

#[test]
fn storage_rows_and_events_roundtrip() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let bundle_id = fixture.barrier.manifest.intent.bundle_id;
    let pool_id = fixture.config.pool_id;
    let successor = fixture
        .barrier
        .manifest
        .swap_statement
        .successor()
        .expect("successor");
    roundtrip(&SwapHeadLockV1 {
        predecessor: fixture.predecessor,
        bundle_id,
        prepared_digest: fixture.barrier.prepared_bundle_digest,
    });
    for cause in [
        SwapTransitionCauseV1::LpUpdate {
            transaction: Hash::new([0x80]),
        },
        SwapTransitionCauseV1::Settlement {
            bundle_id,
            receipt_digest: Hash::new([0x81]),
        },
    ] {
        roundtrip(&SwapTransitionRecordV1 {
            old: fixture.predecessor,
            new: successor,
            position: position(22, 5),
            cause,
        });
    }
    for event in [
        PrivateSwapEventV1::PoolRegistered {
            pool_id,
            config_digest: fixture.config.digest(),
            head: fixture.predecessor,
        },
        PrivateSwapEventV1::PoolUpdated {
            pool_id,
            old: fixture.predecessor,
            new: successor,
        },
        PrivateSwapEventV1::PrepareRegistered {
            bundle_id,
            prepared_bundle_digest: fixture.barrier.prepared_bundle_digest,
            pool_id,
            expiry_height: 100,
        },
        PrivateSwapEventV1::CommitRecorded {
            bundle_id,
            leg_ordinal: 1,
            body_digest: fixture.commits[1].body.digest().expect("body digest"),
        },
        PrivateSwapEventV1::Completed {
            bundle_id,
            receipt_digest: Hash::new([0x82]),
            pool_id,
            successor,
        },
        PrivateSwapEventV1::Released {
            bundle_id,
            prepared_bundle_digest: fixture.barrier.prepared_bundle_digest,
        },
    ] {
        roundtrip(&event);
    }
    roundtrip(&fixture.config);
    roundtrip(&fixture.predecessor);
    roundtrip(&position(7, 9));
    roundtrip(&SwapRuleV1::LadderV1);
    roundtrip(&BASE_IN);
    roundtrip(&QUOTE_IN);
    roundtrip(&PricedCompletionCaptureV1::protocol_default());
    roundtrip(&bundle_id);
}

#[test]
fn ledger_positions_order_by_height_then_transaction() {
    assert!(position(20, 9) < position(21, 0));
    assert!(position(20, 3) < position(20, 4));
    assert_eq!(position(20, 3).max(position(20, 4)), position(20, 4));
}

#[test]
fn storage_keys_use_the_exact_uppercase_frame_spelling() {
    fn key_roundtrip<T>(value: &T)
    where
        T: norito::NoritoSerialize
            + for<'a> norito::NoritoDeserialize<'a>
            + JsonKeyCodec
            + PartialEq
            + std::fmt::Debug,
    {
        let mut json = String::new();
        value.encode_json_key(&mut json);
        let literal: String = norito::json::from_str(&json).expect("quoted key");
        assert_eq!(T::decode_json_key(&literal).expect("key decodes"), *value);
        assert_eq!(
            literal,
            hex::encode_upper(norito::to_bytes(value).expect("key frame"))
        );
        assert!(T::decode_json_key(&literal.to_ascii_lowercase()).is_err());
        assert!(T::decode_json_key(&format!("{literal}00")).is_err());
    }
    let fixture = fixture(BASE_IN, [0, 1]);
    key_roundtrip(&fixture.config.pool_id);
    key_roundtrip(&fixture.barrier.manifest.intent.bundle_id);
    key_roundtrip(&SwapTransitionKeyV1 {
        pool_id: fixture.config.pool_id,
        old_epoch: 4,
    });
    // Transition keys of one pool order by epoch.
    let key = |old_epoch| SwapTransitionKeyV1 {
        pool_id: fixture.config.pool_id,
        old_epoch,
    };
    assert!(key(4) < key(5));
}

#[test]
fn two_item_json_preserves_numeric_bytes_and_bounded_errors() {
    let pair = [0_u8, 255];
    let mut ordinary = String::new();
    two_items_json::serialize(&pair, &mut ordinary);
    assert_eq!(ordinary, "[0,255]");
    crate::checked_container_refusal_controls::audit_write(&ordinary, |out| {
        two_items_json::serialize_bounded(&pair, out)
    });
}

#[test]
fn two_item_arrays_refuse_another_json_arity() {
    let fixture = fixture(BASE_IN, [0, 1]);
    let manifest = &fixture.barrier.manifest;
    let value = norito::json::to_value(manifest).expect("JSON manifest");
    for (count, field) in [(1, "legs"), (3, "leg_statement_digests")] {
        let mut changed = value.clone();
        let items = changed
            .as_object_mut()
            .expect("manifest is a JSON object")
            .get_mut(field)
            .and_then(norito::json::Value::as_array_mut)
            .expect("two-item field is a JSON array");
        assert_eq!(items.len(), 2);
        match count {
            1 => {
                items.pop();
            }
            _ => {
                let extra = items[0].clone();
                items.push(extra);
            }
        }
        assert!(norito::json::from_value::<PricedPrivateSettlementV1>(changed).is_err());
    }
}

/// Exact canonical frame of a signed continuation carrying `instruction`, signed by every one
/// of `signers`: a single-key account for one signer, an all-member multisig account otherwise.
fn signed_continuation_bytes(
    fixture: &fixtures::PricedFixtureV1,
    instruction: impl Into<crate::isi::InstructionBox>,
    signers: &[KeyPair],
) -> u64 {
    use crate::{
        account::{MultisigMember, MultisigPolicy},
        transaction::{SignedTransaction, TransactionBuilder},
    };

    let policy = (signers.len() > 1).then(|| {
        MultisigPolicy::new(
            u16::try_from(signers.len()).expect("few signers"),
            signers
                .iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
                .collect(),
        )
        .expect("all-member policy")
    });
    let sponsor = policy.as_ref().map_or_else(
        || AccountId::new(signers[0].public_key().clone()),
        |policy| AccountId::new_multisig(policy.clone()),
    );
    // Every optional header field at its longest value.
    let mut builder = TransactionBuilder::new(
        fixture.network_id,
        sponsor,
        fixture.barrier.manifest.intent.public_fee_intent.clone(),
    )
    .with_instructions([instruction.into()]);
    builder.set_nonce(core::num::NonZeroU32::MAX);
    builder.set_creation_time(core::time::Duration::from_millis(u64::MAX - 1));
    builder.set_ttl(core::time::Duration::from_millis(1));
    let signed = match &policy {
        None => builder.sign(signers[0].private_key()),
        Some(policy) => {
            builder.sign_multisig_with_policy(policy, signers.iter().map(KeyPair::private_key))
        }
    };
    let wire = signed.encode_wire_v1().expect("wire bytes");
    SignedTransaction::canonical_frame_len_from_wire_len_v1(wire.len())
        .and_then(|bytes| u64::try_from(bytes).ok())
        .expect("canonical frame length")
}

#[test]
fn signed_continuations_fit_the_pinned_transaction_bound_for_every_committee_suite() {
    use crate::isi::private_swap::{
        RecordPricedSettlementCommitV1, ReleaseExpiredPricedSettlementV1,
    };

    let fixture = fixture(BASE_IN, [0, 1]);
    let bls = fixture.commits[0].clone();
    let mut mldsa = bls.clone();
    mldsa.quorum_signature = fixtures::mldsa_quorum_signature(0x5A);
    let signers = |algorithm, count: u8| {
        (1..=count)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], algorithm))
            .collect::<Vec<_>>()
    };
    let commit = |certificate: &PricedPhaseCertificateV1, signers: &[KeyPair]| {
        signed_continuation_bytes(
            &fixture,
            RecordPricedSettlementCommitV1::new(certificate.clone()),
            signers,
        )
    };
    let bound = PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1;
    let maximum = u8::try_from(crate::privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1)
        .expect("sixteen signers");
    // An ML-DSA-65 committee adds 9,862 bytes to the carrier. A single-key account of
    // either algorithm fits.
    for (algorithm, count, bls_bytes, mldsa_bytes) in [
        (Algorithm::Ed25519, 1, 944, 10_806),
        (Algorithm::Ed25519, maximum, 4_017, 13_879),
        (Algorithm::MlDsa, 1, 9_356, 19_218),
    ] {
        let keys = signers(algorithm, count);
        assert_eq!(
            [commit(&bls, &keys), commit(&mldsa, &keys)],
            [bls_bytes, mldsa_bytes],
            "{count} {algorithm:?} signers"
        );
        assert!(mldsa_bytes <= bound);
    }
    // An all-ML-DSA multisig account outgrows the bound by its own keys and signatures, in
    // either committee suite: beyond six members under BLS and five under ML-DSA.
    for (certificate, members) in [(&bls, 6), (&mldsa, 5)] {
        assert!(commit(certificate, &signers(Algorithm::MlDsa, members)) <= bound);
        assert!(commit(certificate, &signers(Algorithm::MlDsa, members + 1)) > bound);
    }
    // A release carries no certificate.
    let release = ReleaseExpiredPricedSettlementV1::new(
        fixture.barrier.manifest.intent.bundle_id,
        fixture.barrier.prepared_bundle_digest,
    );
    assert_eq!(
        signed_continuation_bytes(&fixture, release, &signers(Algorithm::Ed25519, 1)),
        560
    );
}

#[test]
fn priced_resource_locks_and_bin_count_are_pinned() {
    assert_eq!(
        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1,
        2 * PRICED_SETTLEMENT_RESOURCE_LOCKS_PER_LEG_V1
    );
    assert_eq!(PRICED_SETTLEMENT_RESOURCE_LOCKS_V1, 16);
    assert_eq!(PRIVATE_SWAP_BIN_COUNT_V1, 64);
    const { assert!(PRIVATE_SWAP_MAX_PROOF_BYTES_V1 >= PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1) };
}
