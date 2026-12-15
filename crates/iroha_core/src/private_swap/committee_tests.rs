//! The priced committee check and its Prepare signer.
//!
//! The three-proof test verifies the shared APX1 swap and both local APZ1
//! payments with the linked systems. The refusal and staging tests also use
//! [`ProbeLegProofsV1`] for call counts and verifier fault injection.

#[path = "three_proof_tests.rs"]
pub(crate) mod three_proof_tests;

use std::cell::Cell;

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::nexus::{
    ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, LedgerSwapStatementV1, PRIVATE_SWAP_MAX_PROOF_BYTES_V1,
    PricedPrivateSettlementV1, PrivateSettlementAuthorityCatalogV1, PrivateSettlementDeltaV1,
    PrivateSettlementPhaseV1, PrivateSettlementProofProfileV1, PrivateSettlementProofStatementV1,
    priced_authority_catalog_from_leg_authorities_v1, priced_phase_body_v1,
    private_settlement_proof_digest_v1, private_swap_proof_digest_v1,
};
use iroha_model_base::peer::PeerId;

use super::{
    apx1_tests::{APX1_WIRE_BYTES, Apx1SwapV1, shape_apx1_market_v1},
    committee::{
        PricedCommitteeRefusalV1, PricedLegProofSystemV1, PricedLocalLegV1, PricedPrepareRequestV1,
        PricedSharedEvidenceV1, PricedVerifiedLegV1, verify_priced_prepare_leg_v1,
    },
    planner::{PrivateSwapLedgerErrorV1, PrivateSwapLedgerReadV1},
    protocol::{
        Apx1PrivateSwapProofSystemV1, PrivateSwapProofErrorV1, PrivateSwapProofSystemV1,
        apx1_verifier_error_v1,
    },
    tests::{EXPIRY_HEIGHT, PricedCoreFixtureV1, TestLedgerV1, priced_fixture_with_market},
};
use crate::{
    privacy_engines::{
        atomic_private_settlement::AtomicPrivateSettlementProofErrorV1,
        private_swap::ProofManagedNoteStarkErrorV1,
    },
    private_settlement::{
        PrivateSettlementCommitteeErrorV1,
        sidecar_store::{
            PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1,
            PrivateSettlementFileSidecarStoreV1, PrivateSettlementSidecarStoreConfigV1,
            PrivateSettlementSidecarStoreErrorV1, priced_shared_record_admitted_v1,
            priced_shared_record_len_v1,
        },
    },
};

/// Prefix of every APZ1 probe proof.
const PROBE_PREFIX_V1: &[u8] = b"APZ1-PROBE:";

/// An APZ1 probe proof of `statement`; `salt` stands for the prover's
/// randomness, so two honest proofs of one statement may differ.
pub(crate) fn probe_leg_proof_v1(
    statement: &PrivateSettlementProofStatementV1,
    salt: u8,
) -> Vec<u8> {
    let digest: [u8; Hash::LENGTH] = statement.digest().expect("statement digest").into();
    [PROBE_PREFIX_V1, digest.as_slice(), &[salt]].concat()
}

/// The test-only stand-in for a priced-intent APZ1 verifier.
///
/// It accepts exactly a probe proof of a live leg statement whose digest the
/// manifest names, and it counts its calls. `stop` makes it answer a verifier
/// stop instead.
#[derive(Default)]
pub(crate) struct ProbeLegProofsV1 {
    calls: Cell<usize>,
    stop: Option<AtomicPrivateSettlementProofErrorV1>,
}

impl ProbeLegProofsV1 {
    /// A probe that answers `error` to every call.
    pub(crate) fn stopping(error: AtomicPrivateSettlementProofErrorV1) -> Self {
        Self {
            calls: Cell::new(0),
            stop: Some(error),
        }
    }

    /// How often the probe was called.
    pub(crate) fn calls(&self) -> usize {
        self.calls.get()
    }
}

impl PricedLegProofSystemV1 for ProbeLegProofsV1 {
    fn verify_leg(
        &self,
        manifest: &PricedPrivateSettlementV1,
        statement: &PrivateSettlementProofStatementV1,
        proof: &[u8],
        current_height: u64,
    ) -> Result<(), AtomicPrivateSettlementProofErrorV1> {
        self.calls.set(self.calls.get() + 1);
        if let Some(error) = self.stop {
            return Err(error);
        }
        let digest = statement.digest().expect("statement digest");
        let named = manifest
            .leg_statement_digests
            .get(usize::from(statement.leg_ordinal));
        let digest_bytes: [u8; Hash::LENGTH] = digest.into();
        if statement.bundle_id != manifest.intent.bundle_id.0
            || named != Some(&digest)
            || current_height > statement.expiry_height
            || proof.len() != PROBE_PREFIX_V1.len() + Hash::LENGTH + 1
            || !proof.starts_with(PROBE_PREFIX_V1)
            || proof[PROBE_PREFIX_V1.len()..PROBE_PREFIX_V1.len() + Hash::LENGTH] != digest_bytes
        {
            return Err(AtomicPrivateSettlementProofErrorV1::InvalidProof);
        }
        Ok(())
    }
}

/// One priced settlement on the fixture's first market with the evidence its
/// committees receive: the honest APX1 swap, both leg statements, the APZ1
/// probe proofs and every digest the manifest binds.
#[derive(Clone)]
pub(crate) struct PricedEvidenceV1 {
    /// The manifest both committees certify.
    pub(crate) manifest: PricedPrivateSettlementV1,
    /// The compact authority catalog of both legs.
    pub(crate) authorities: PrivateSettlementAuthorityCatalogV1,
    /// Both deltas, in leg order.
    pub(crate) deltas: [PrivateSettlementDeltaV1; 2],
    /// Both leg statements, in leg order.
    pub(crate) statements: [PrivateSettlementProofStatementV1; 2],
    /// Both APZ1 probe proofs, in leg order.
    pub(crate) apz: [Vec<u8>; 2],
    /// The APX1 wire.
    pub(crate) apx: Vec<u8>,
}

impl PricedEvidenceV1 {
    /// The honest swap from the heads in `ledger`, with the APX1 wire `prove`
    /// returns for its statement.
    pub(crate) fn build(
        fixture: &PricedCoreFixtureV1,
        ledger: &TestLedgerV1,
        prove: impl FnOnce(&Apx1SwapV1, &LedgerSwapStatementV1) -> Vec<u8>,
    ) -> Self {
        let market = &fixture.market;
        let swap = Apx1SwapV1::honest(market, EXPIRY_HEIGHT);
        let spec = swap.spec();
        let (manifest, deltas) = fixture.manifest_with(ledger, market, &spec, Some(&swap.inputs));
        let intent = &manifest.intent;
        let material = &intent.material;
        let paying = usize::from(intent.swap.paying_ordinal);
        let profile = PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient;
        let statements = [0_usize, 1].map(|index| {
            let delta = &deltas[index];
            let memo = if index == paying {
                swap.inputs.paying.memo
            } else {
                swap.inputs.delivering.memo
            };
            PrivateSettlementProofStatementV1 {
                account_funding: None,
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                profile,
                proof_profile_digest: profile.digest(),
                network_id: material.network_id,
                bundle_id: intent.bundle_id.0,
                leg_ordinal: delta.leg_ordinal,
                route: delta.route,
                authority_context_height: material.authority_context_height,
                pool_id: delta.pool_id,
                asset_binding_commitment: delta.asset_binding_commitment,
                anchor_root: delta.anchor_root,
                anchor_epoch: delta.anchor_epoch,
                nullifiers: delta.nullifiers.clone(),
                output_commitments: delta.output_commitments.clone(),
                encrypted_outputs: delta.encrypted_outputs.clone(),
                // The slot-zero memo of the leg's economic role.
                audit_plaintext_commitment: Hash::prehashed(memo),
                audit_input_commitment: [0xA1 + u8::try_from(index).expect("leg index"); 32],
                audit_capsule_digest: delta.capsule_digest,
                audit_policy_digest: delta.audit_policy_digest,
                audit_key_epoch: delta.audit_key_epoch,
                fee_intent_digest: material.fee_intent_digest,
                reimbursement_terms_commitment: material.reimbursement_terms_commitment,
                reimbursement_leg_ordinal: material.reimbursement_leg_ordinal,
                expiry_height: material.expiry_height,
            }
        });
        let apz = [0, 1].map(|index| probe_leg_proof_v1(&statements[index], 0));
        let apx = prove(&swap, &manifest.swap_statement);
        let authorities = priced_authority_catalog_from_leg_authorities_v1(
            &manifest.routes(),
            &[fixture.authority(market, 0), fixture.authority(market, 1)],
        )
        .expect("fixture authority catalog");
        let mut evidence = Self {
            manifest,
            authorities,
            deltas,
            statements,
            apz,
            apx,
        };
        evidence.rebind(fixture);
        evidence
    }

    /// Recompute every digest the deltas and the manifest bind from the
    /// statements, the probe proofs, the swap statement and the APX1 wire.
    pub(crate) fn rebind(&mut self, fixture: &PricedCoreFixtureV1) {
        for index in 0..2 {
            let statement_digest = self.statements[index].digest().expect("statement digest");
            let delta = &mut self.deltas[index];
            delta.statement_digest = statement_digest;
            delta.proof_digest = private_settlement_proof_digest_v1(&self.apz[index]);
            self.manifest.legs[index].delta_digest = delta.digest().expect("delta digest");
            self.manifest.leg_statement_digests[index] = statement_digest;
        }
        let adapter = Apx1PrivateSwapProofSystemV1;
        let resolved = adapter
            .resolve_statement(&self.manifest.swap_statement, &fixture.market.config)
            .expect("the swap statement resolves");
        self.manifest.swap_statement_digest = adapter
            .statement_digest(&resolved)
            .expect("the swap statement digest");
        self.manifest.swap_proof_digest = private_swap_proof_digest_v1(&self.apx);
        self.manifest.shared_evidence_digest =
            self.shared().digest().expect("shared evidence digest");
    }

    /// The object both committees receive.
    pub(crate) fn shared(&self) -> PricedSharedEvidenceV1 {
        PricedSharedEvidenceV1 {
            leg_statements: self.statements.clone(),
            swap_statement: self.manifest.swap_statement,
            apx_proof: self.apx.clone(),
        }
    }

    /// A member's request for leg `leg`.
    pub(crate) fn request(&self, leg: usize) -> PricedPrepareRequestV1 {
        PricedPrepareRequestV1 {
            manifest: self.manifest.clone(),
            authorities: self.authorities.clone(),
            leg_ordinal: u8::try_from(leg).expect("leg ordinal"),
            shared: self.shared(),
            local: PricedLocalLegV1 {
                statement: self.statements[leg].clone(),
                apz_proof: self.apz[leg].clone(),
                delta: self.deltas[leg].clone(),
            },
        }
    }
}

/// The consensus identity of fixture key `index`.
fn member(fixture: &PricedCoreFixtureV1, index: usize) -> PeerId {
    PeerId::from(fixture.keys[index].public_key().clone())
}

#[test]
fn priced_verification_identity_separates_members_heights_networks_and_all_proof_inputs() {
    use super::availability::priced_proof_key_v1;
    use three_proof_tests::{ExchangeProofsV1, exchange_with_proofs};

    let (fixture, evidence, _) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
    let request = evidence.request(0);
    let context = fixture.context((20, 0));
    let config = &fixture.market.config;
    let key = |i,
               at: &super::planner::PricedExecutionContextV1,
               pool: &iroha_data_model::nexus::SwapPoolConfigV1,
               r: &PricedPrepareRequestV1| {
        priced_proof_key_v1(
            &member(&fixture, i),
            at,
            &r.manifest.intent,
            pool,
            r.shared.digest().unwrap(),
            r.local.digest().unwrap(),
        )
        .unwrap()
    };
    let original = key(0, &context, config, &request);
    assert_eq!(original, key(0, &context, config, &request));
    assert_ne!(original, key(1, &context, config, &request));
    assert_ne!(
        original,
        key(0, &fixture.context((21, 0)), config, &request)
    );
    let mut foreign = fixture.context((20, 0));
    foreign.network_id = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"different network")),
    );
    assert_ne!(original, key(0, &foreign, config, &request));
    let mut other = config.clone();
    other.bin_step += 1;
    assert_ne!(original, key(0, &context, &other, &request));
    let mut changed = request.clone();
    changed.manifest.intent.material.expiry_height += 1;
    assert_ne!(original, key(0, &context, config, &changed));
    let mut changed = request.clone();
    changed.shared.apx_proof.push(1);
    assert_ne!(original, key(0, &context, config, &changed));
    let mut changed = request.clone();
    changed.local.apz_proof.push(1);
    assert_ne!(original, key(0, &context, config, &changed));
    let mut changed = request.clone();
    changed.shared.swap_statement.paying = changed.shared.swap_statement.delivering;
    assert_ne!(original, key(0, &context, config, &changed));
    let mut changed = request.clone();
    changed.local.statement.leg_ordinal = 1;
    assert_ne!(original, key(0, &context, config, &changed));
}

/// Verify `request` as fixture member `index` against `ledger` at height 20.
fn verify_as(
    fixture: &PricedCoreFixtureV1,
    ledger: &impl PrivateSwapLedgerReadV1,
    leg_proofs: &ProbeLegProofsV1,
    index: usize,
    request: &PricedPrepareRequestV1,
) -> Result<PricedVerifiedLegV1, PricedCommitteeRefusalV1> {
    verify_priced_prepare_leg_v1(
        ledger,
        &fixture.context((20, 0)),
        &fixture.admission(),
        &Apx1PrivateSwapProofSystemV1,
        leg_proofs,
        &member(fixture, index),
        request,
    )
}

/// Open a sidecar store with the default bounds in `path`.
///
/// The store root is the child `sidecar`: the store creates it owner-only,
/// while an existing temporary directory need not be mode 0700.
pub(crate) fn open_store(path: &std::path::Path) -> PrivateSettlementFileSidecarStoreV1 {
    PrivateSettlementFileSidecarStoreV1::open(
        path.join("sidecar"),
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .expect("open the sidecar store")
}

/// Nothing priced is staged in `store` for either leg of `evidence`.
fn assert_nothing_staged(store: &PrivateSettlementFileSidecarStoreV1, evidence: &PricedEvidenceV1) {
    let bundle = evidence.manifest.intent.bundle_id.0;
    for leg in 0..2 {
        assert_eq!(store.staged_priced_prepare_v1(bundle, leg), Ok(None));
    }
    assert_eq!(
        store.priced_shared_evidence_v1(evidence.manifest.shared_evidence_digest),
        Ok(None)
    );
}

#[test]
fn verifier_stops_keep_their_class_and_every_judgement_is_the_uniform_refusal() {
    use ProofManagedNoteStarkErrorV1 as Apx;
    for (error, class) in [
        (Apx::Resource, PrivateSwapProofErrorV1::ResourceLimit),
        (Apx::InvalidProfile, PrivateSwapProofErrorV1::Fault),
        (Apx::Internal, PrivateSwapProofErrorV1::Fault),
        (Apx::InvalidTrace, PrivateSwapProofErrorV1::Proof),
        (Apx::Copy, PrivateSwapProofErrorV1::Proof),
        (Apx::Constraint, PrivateSwapProofErrorV1::Proof),
        (Apx::ProofWire, PrivateSwapProofErrorV1::Proof),
        (Apx::TraceOpening, PrivateSwapProofErrorV1::Proof),
        (Apx::Composition, PrivateSwapProofErrorV1::Proof),
        (Apx::Fri, PrivateSwapProofErrorV1::Proof),
        (Apx::Transcript, PrivateSwapProofErrorV1::Proof),
        (Apx::Randomness, PrivateSwapProofErrorV1::Proof),
    ] {
        assert_eq!(apx1_verifier_error_v1(error), class, "{error:?}");
    }

    use AtomicPrivateSettlementProofErrorV1 as Apz;
    use PricedCommitteeRefusalV1 as Refusal;
    use PrivateSettlementCommitteeErrorV1 as Answer;
    for (refusal, answer) in [
        (
            Refusal::SwapProof(PrivateSwapProofErrorV1::ResourceLimit),
            Answer::VerifierResourceLimit,
        ),
        (
            Refusal::LegProof(Apz::ResourceLimit),
            Answer::VerifierResourceLimit,
        ),
        (
            Refusal::SwapProof(PrivateSwapProofErrorV1::Fault),
            Answer::VerifierFault,
        ),
        (
            Refusal::LegProof(Apz::ProverInvariant),
            Answer::VerifierFault,
        ),
        (
            Refusal::LegProof(Apz::SelfVerification),
            Answer::VerifierFault,
        ),
        (
            Refusal::LegProof(Apz::RandomnessUnavailable),
            Answer::VerifierFault,
        ),
        (
            Refusal::LegProof(Apz::UnhealthyRandomness),
            Answer::VerifierFault,
        ),
        (
            Refusal::SwapProof(PrivateSwapProofErrorV1::Proof),
            Answer::Rejected,
        ),
        (
            Refusal::SwapProof(PrivateSwapProofErrorV1::Statement),
            Answer::Rejected,
        ),
        (Refusal::LegProof(Apz::InvalidProof), Answer::Rejected),
        (
            Refusal::Ledger(PrivateSwapLedgerErrorV1::Conflict),
            Answer::Rejected,
        ),
        (Refusal::Request, Answer::Rejected),
        (Refusal::Membership, Answer::Rejected),
        (Refusal::SharedEvidence, Answer::Rejected),
        (Refusal::Statement, Answer::Rejected),
        (Refusal::Slot, Answer::Rejected),
        (Refusal::SwapBinding, Answer::Rejected),
        (
            Refusal::Ledger(PrivateSwapLedgerErrorV1::Anchor),
            Answer::Rejected,
        ),
        (Refusal::Body, Answer::Rejected),
    ] {
        assert_eq!(refusal.redact(), answer, "{refusal:?}");
    }
}

#[test]
fn the_new_record_envelope_holds_the_shared_evidence_of_any_admitted_swap_wire() {
    let fixture = priced_fixture_with_market(false, shape_apx1_market_v1);
    let evidence = PricedEvidenceV1::build(&fixture, &fixture.ledger, |_, _| {
        vec![0xA5; APX1_WIRE_BYTES]
    });
    let shared = evidence.shared();
    let length = priced_shared_record_len_v1(&shared);
    // Both fixed-shape statements, the swap statement and the framing add
    // little to the 2,529,520-byte wire.
    assert!(length > APX1_WIRE_BYTES && length < APX1_WIRE_BYTES + 16 * 1024);
    assert!(length as u64 <= PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1);
    assert_eq!(priced_shared_record_admitted_v1(&shared), Ok(()));

    // So does the largest wire a committee accepts at all; a larger object
    // is refused by the envelope.
    let mut largest = shared.clone();
    largest.apx_proof = vec![0xA5; PRIVATE_SWAP_MAX_PROOF_BYTES_V1];
    assert_eq!(priced_shared_record_admitted_v1(&largest), Ok(()));
    let mut oversized = shared;
    oversized.apx_proof =
        vec![
            0xA5;
            usize::try_from(PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1)
                .expect("envelope fits usize")
        ];
    assert_eq!(
        priced_shared_record_admitted_v1(&oversized),
        Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
    );
}

#[test]
fn priced_prepare_checks_both_routes_at_the_committed_closing_anchor() {
    use std::num::NonZeroU64;

    use iroha_data_model::block::BlockHeader;
    use iroha_model_base::chain::ChainId;

    use super::{
        protocol::probe::{
            PROBE_PROOF_V1, PrivateSwapProofProbeForTestV1, probe_statement_digest_v1,
        },
        tests::world_with_predecessor,
    };
    use crate::{
        kura::Kura,
        private_settlement::global_state::tests::install_private_settlement_authority_fixture,
        query::store::LiveQueryStore,
        state::{State, private_swap_execution::PricedCommitteeViewV1},
    };

    let fixture = priced_fixture_with_market(true, shape_apx1_market_v1);
    let ledger = &fixture.ledger;
    let evidence = PricedEvidenceV1::build(&fixture, ledger, |_, _| PROBE_PROOF_V1.to_vec());
    let mut request = evidence.request(0);
    request.manifest.swap_statement_digest =
        probe_statement_digest_v1(&request.manifest.swap_statement, &fixture.market.config);
    let state = State::new_with_chain_and_network_id_for_testing(
        crate::pipeline::overlay::test_support::with_global_root(world_with_predecessor(
            ledger, ledger,
        )),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("priced-prepare-closing"),
        fixture.network_id,
    );
    install_private_settlement_authority_fixture(
        &state,
        &fixture.ordinary_receipt.manifest,
        &fixture.ordinary_receipt.authority_catalog,
        &fixture.keys,
    );
    // The other leg closes at anchor 19. The committee at context 10 remains valid.
    let mut world = state.world.block();
    world
        .sumeragi_lanes
        .get_mut()
        .lane_mut(request.manifest.legs[1].route.lane_id)
        .expect("second route")
        .closing = Some(19);
    world.commit();

    let swap = PrivateSwapProofProbeForTestV1::default();
    let leg = ProbeLegProofsV1::default();
    for height in 1..=19 {
        state.append_committed_block_header_for_tests(BlockHeader::new(
            NonZeroU64::new(height).unwrap(),
            None,
            None,
            0,
            0,
        ));
        if height < 18 {
            continue;
        }
        let view = state.view();
        let committee = PricedCommitteeViewV1::read(&view, height).expect("committed policy");
        let result = verify_priced_prepare_leg_v1(
            &committee.ledger,
            &committee.context,
            &committee.admission(),
            &swap,
            &leg,
            &member(&fixture, 0),
            &request,
        );
        if height == 18 {
            assert_eq!(result.expect("last open anchor").verified_at_height(), 18);
        } else {
            assert_eq!(
                result,
                Err(PricedCommitteeRefusalV1::Ledger(
                    PrivateSwapLedgerErrorV1::NotePool
                ))
            );
        }
        assert_eq!((swap.verified.get(), leg.calls()), (1, 1));
    }
}

#[test]
fn priced_availability_and_prepare_require_a_fresh_anchor_but_completion_only_retention() {
    use iroha_data_model::nexus::PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1 as WINDOW;

    use super::{
        committee::check_priced_note_for_vote_v1,
        planner::{PricedLegKeysSeenV1, plan_note_leg_v1},
    };

    let fixture = priced_fixture_with_market(false, shape_apx1_market_v1);
    let evidence = PricedEvidenceV1::build(&fixture, &fixture.ledger, |_, _| {
        vec![0xA5; APX1_WIRE_BYTES]
    });
    let delta = &evidence.deltas[0];
    let intent = &evidence.manifest.intent;
    let key = fixture.market.sides[0].key();
    // Relabel the in-memory head while keeping the original anchor row.
    // This isolates the window test without constructing a thousand blocks.
    for (age, expected) in [
        (WINDOW, Ok(())),
        (WINDOW + 1, Err(PrivateSwapLedgerErrorV1::Anchor)),
    ] {
        let mut ledger = fixture.ledger.clone();
        ledger.notes.pools.get_mut(&key).unwrap().epoch = delta.anchor_epoch + age;
        // The previous upload check used just this completion dry run.
        plan_note_leg_v1(
            &ledger,
            &intent.material,
            intent.bundle_id.0,
            delta.leg_ordinal,
            delta,
            20,
            Hash::prehashed([0; Hash::LENGTH]),
            &mut PricedLegKeysSeenV1::default(),
        )
        .expect("a registered leg can still complete");
        assert_eq!(
            check_priced_note_for_vote_v1(&ledger, intent, delta, 20),
            expected
        );
    }
}

#[test]
fn priced_prepare_rejects_account_funding_on_either_shared_leg() {
    use iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1;

    let fixture = priced_fixture_with_market(false, shape_apx1_market_v1);
    let evidence = PricedEvidenceV1::build(&fixture, &fixture.ledger, |_, _| {
        vec![0xA5; APX1_WIRE_BYTES]
    });
    for index in 0..2 {
        let mut changed = evidence.clone();
        let statement = &mut changed.statements[index];
        let batch_digest = Hash::new(b"public payout plan");
        statement.account_funding = Some(PrivateSettlementFundingRootV1 {
            batch_digest,
            commitment: statement.output_commitments[0],
            retirement_nonce: [7; 32],
            root: iroha_data_model::privacy::PrivacyRootV1::new([0x67; 32]),
            position: 0,
            path: [[0; 32]; 32],
        });
        changed.deltas[index].account_batch_digest = Some(batch_digest);
        changed.apz[index] = probe_leg_proof_v1(statement, 0);
        changed.rebind(&fixture);
        changed.deltas[index]
            .validate_against(&changed.statements[index])
            .expect("aligned account statement and delta");
        for leg in 0..2 {
            let probe = ProbeLegProofsV1::default();
            let result = verify_as(
                &fixture,
                &fixture.ledger,
                &probe,
                leg,
                &changed.request(leg),
            );
            assert!(matches!(result, Err(PricedCommitteeRefusalV1::Statement)));
            assert_eq!(probe.calls(), 0);
        }
    }
}

/// The committee check over a genuine APX1 wire: what it accepts, what it
/// refuses and in which order, and what the signer stages before it signs.
#[test]
#[allow(clippy::too_many_lines)]
fn a_priced_committee_signs_a_genuine_swap_only_after_both_proofs_and_durable_staging() {
    let (fixture, evidence, audits) =
        three_proof_tests::exchange_with_proofs(three_proof_tests::ExchangeProofsV1::SwapOnly);
    let ledger = &fixture.ledger;
    assert_eq!(evidence.apx.len(), APX1_WIRE_BYTES);
    let bundle = evidence.manifest.intent.bundle_id;

    // Both legs pass, each derives exactly its Prepare body, and each probe
    // call is the member's own leg.
    let mut verified = Vec::new();
    for leg in 0..2 {
        let probe = ProbeLegProofsV1::default();
        let accepted = verify_as(&fixture, ledger, &probe, leg, &evidence.request(leg))
            .expect("a member accepts its genuine leg");
        assert_eq!(probe.calls(), 1);
        assert_eq!(
            *accepted.prepare_body(),
            priced_phase_body_v1(
                &evidence.manifest,
                &evidence.authorities,
                leg,
                PrivateSettlementPhaseV1::Prepare,
                None,
            )
            .expect("Prepare body")
        );
        assert_eq!(accepted.bundle_id(), bundle);
        assert_eq!(usize::from(accepted.leg_ordinal()), leg);
        assert_eq!(
            accepted.shared_evidence_digest(),
            evidence.manifest.shared_evidence_digest
        );
        assert_eq!(accepted.verified_at_height(), 20);
        let keys = accepted.keys();
        let delta = &evidence.deltas[leg];
        assert_eq!(
            (keys.anchor_epoch, keys.anchor_root),
            (delta.anchor_epoch, delta.anchor_root)
        );
        assert_eq!(keys.nullifiers, delta.nullifiers);
        assert_eq!(keys.output_commitments, delta.output_commitments);
        verified.push(accepted);
    }
    assert!(verified[0].overlaps(verified[0].keys()));
    assert!(!verified[0].overlaps(verified[1].keys()));

    // A validator outside the leg's committee is refused before any proof.
    let outsider = PeerId::from(
        KeyPair::from_seed(vec![0x77; 32], Algorithm::BlsNormal)
            .public_key()
            .clone(),
    );
    let probe = ProbeLegProofsV1::default();
    assert_eq!(
        verify_priced_prepare_leg_v1(
            ledger,
            &fixture.context((20, 0)),
            &fixture.admission(),
            &Apx1PrivateSwapProofSystemV1,
            &probe,
            &outsider,
            &evidence.request(0),
        ),
        Err(PricedCommitteeRefusalV1::Membership)
    );
    assert_eq!(probe.calls(), 0);

    // The same wire for a statement with one changed public field, every
    // digest rebound to the changed statement: APX1 refuses, the leg proof
    // is never reached.
    let mut changed = evidence.clone();
    changed.manifest.swap_statement.new_root.0[7] ^= 1;
    changed.rebind(&fixture);
    assert_ne!(
        changed.manifest.swap_statement_digest,
        evidence.manifest.swap_statement_digest
    );
    // One flipped wire byte, `P` and the shared address rebound.
    let mut flipped = evidence.clone();
    flipped.apx[APX1_WIRE_BYTES / 2] ^= 1;
    flipped.rebind(&fixture);
    for (name, case) in [("changed new root", &changed), ("flipped byte", &flipped)] {
        for leg in 0..2 {
            let probe = ProbeLegProofsV1::default();
            assert_eq!(
                verify_as(&fixture, ledger, &probe, leg, &case.request(leg)),
                Err(PricedCommitteeRefusalV1::SwapProof(
                    PrivateSwapProofErrorV1::Proof
                )),
                "{name}, leg {leg}"
            );
            assert_eq!(probe.calls(), 0, "{name}: APX1 runs before APZ1");
        }
    }

    // Unbound evidence is refused before either proof: a flipped byte under
    // the old shared address, the old `P`, or another leg's slot-zero memo.
    let mut unaddressed = evidence.request(0);
    unaddressed.shared.apx_proof[4] ^= 1;
    let mut unbound = flipped.clone();
    unbound.manifest.swap_proof_digest = evidence.manifest.swap_proof_digest;
    let mut memo = evidence.clone();
    memo.statements[1].audit_plaintext_commitment = Hash::prehashed([0x0B; 32]);
    memo.rebind(&fixture);
    for (name, request, refusal) in [
        (
            "old address",
            &unaddressed,
            PricedCommitteeRefusalV1::SharedEvidence,
        ),
        (
            "old P",
            &unbound.request(0),
            PricedCommitteeRefusalV1::SwapBinding,
        ),
        (
            "other memo",
            &memo.request(0),
            PricedCommitteeRefusalV1::Slot,
        ),
    ] {
        let probe = ProbeLegProofsV1::default();
        assert_eq!(
            verify_as(&fixture, ledger, &probe, 0, request),
            Err(refusal),
            "{name}"
        );
        assert_eq!(probe.calls(), 0, "{name}");
    }

    // A wrong leg proof, its digest rebound into the delta and the manifest,
    // is refused by the leg verifier after APX1 accepted the swap.
    let mut wrong_leg = evidence.clone();
    wrong_leg.apz[0][PROBE_PREFIX_V1.len()] ^= 1;
    wrong_leg.rebind(&fixture);
    let probe = ProbeLegProofsV1::default();
    assert_eq!(
        verify_as(&fixture, ledger, &probe, 0, &wrong_leg.request(0)),
        Err(PricedCommitteeRefusalV1::LegProof(
            AtomicPrivateSettlementProofErrorV1::InvalidProof
        ))
    );
    assert_eq!(probe.calls(), 1);

    // Isolate verifier stops and staging with probe payments. The State
    // relayer test exercises the signer with real audit and availability evidence.
    let temp = tempfile::tempdir().expect("tempdir");
    let store = open_store(temp.path());
    let vote = |store: &PrivateSettlementFileSidecarStoreV1,
                case: &PricedEvidenceV1,
                leg_proofs: &ProbeLegProofsV1| {
        let request = case.request(0);
        let verified = verify_as(&fixture, ledger, leg_proofs, 0, &request)
            .map_err(PricedCommitteeRefusalV1::redact)?;
        let (upload, body) = three_proof_tests::fixture_upload(&request, &audits[0]);
        store
            .retain_priced_material_v1(&upload, body)
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
        store
            .stage_priced_prepare_v1(&request.shared, &verified)
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
        super::protocol::sign_priced_phase_vote_v1(*verified.prepare_body(), &fixture.keys[0])
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)
    };
    for (name, case, leg_proofs, answer) in [
        (
            "changed new root",
            &changed,
            ProbeLegProofsV1::default(),
            PrivateSettlementCommitteeErrorV1::Rejected,
        ),
        (
            "flipped byte",
            &flipped,
            ProbeLegProofsV1::default(),
            PrivateSettlementCommitteeErrorV1::Rejected,
        ),
        (
            "wrong leg proof",
            &wrong_leg,
            ProbeLegProofsV1::default(),
            PrivateSettlementCommitteeErrorV1::Rejected,
        ),
        (
            "leg verifier resource stop",
            &evidence,
            ProbeLegProofsV1::stopping(AtomicPrivateSettlementProofErrorV1::ResourceLimit),
            PrivateSettlementCommitteeErrorV1::VerifierResourceLimit,
        ),
        (
            "leg verifier fault",
            &evidence,
            ProbeLegProofsV1::stopping(AtomicPrivateSettlementProofErrorV1::ProverInvariant),
            PrivateSettlementCommitteeErrorV1::VerifierFault,
        ),
    ] {
        assert_eq!(vote(&store, case, &leg_proofs), Err(answer), "{name}");
        assert_nothing_staged(&store, case);
    }
    assert_nothing_staged(&store, &evidence);
    assert_eq!(
        store.stage_priced_prepare_v1(&evidence.shared(), &verified[0]),
        Err(PrivateSettlementSidecarStoreErrorV1::InvalidTransition)
    );
    three_proof_tests::assert_custody_files(temp.path(), &[]);

    // The honest leg is staged with the shared object, then signed.
    let first = vote(&store, &evidence, &ProbeLegProofsV1::default()).expect("Prepare vote");
    three_proof_tests::assert_custody_files(temp.path(), &["apl1", "apq1", "apw1"]);
    assert_eq!(first.body, *verified[0].prepare_body());
    assert_eq!(first.signer, member(&fixture, 0));
    let staged = store
        .staged_priced_prepare_v1(bundle.0, 0)
        .expect("store read")
        .expect("the leg is staged");
    assert!(staged.same_result_as(&verified[0]));
    assert_eq!(
        store.priced_shared_evidence_v1(evidence.manifest.shared_evidence_digest),
        Ok(Some(evidence.shared()))
    );
    assert_eq!(store.staged_priced_prepare_v1(bundle.0, 1), Ok(None));

    // An exact retry signs the same body again, also after a restart.
    assert_eq!(
        vote(&store, &evidence, &ProbeLegProofsV1::default()),
        Ok(first.clone())
    );
    drop(store);
    for extension in ["apl1", "apw1"] {
        three_proof_tests::with_missing_record(temp.path(), extension, || {
            assert!(matches!(
                PrivateSettlementFileSidecarStoreV1::open(
                    temp.path().join("sidecar"),
                    PrivateSettlementSidecarStoreConfigV1::default(),
                ),
                Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
            ));
        });
    }
    let store = open_store(temp.path());
    assert_eq!(
        store
            .staged_priced_prepare_v1(bundle.0, 0)
            .expect("store read"),
        Some(staged)
    );
    assert_eq!(
        store.priced_shared_evidence_v1(evidence.manifest.shared_evidence_digest),
        Ok(Some(evidence.shared()))
    );
    assert_eq!(
        vote(&store, &evidence, &ProbeLegProofsV1::default()),
        Ok(first)
    );

    // Another valid leg proof for the same leg (other prover randomness)
    // makes another Prepare body: the member never signs it.
    let mut reproved = evidence.clone();
    reproved.apz[0] = probe_leg_proof_v1(&reproved.statements[0], 1);
    reproved.rebind(&fixture);
    let probe = ProbeLegProofsV1::default();
    let other = verify_as(&fixture, ledger, &probe, 0, &reproved.request(0))
        .expect("the other proof verifies");
    assert_ne!(other.prepare_body(), verified[0].prepare_body());
    assert_eq!(
        vote(&store, &reproved, &ProbeLegProofsV1::default()),
        Err(PrivateSettlementCommitteeErrorV1::Rejected)
    );
    assert_eq!(
        store.stage_priced_prepare_v1(&reproved.shared(), &other),
        Err(PrivateSettlementSidecarStoreErrorV1::Conflict)
    );
}
