//! The test-only native chain shared by model and node fixtures.
//!
//! The parent supplies the model path and checked admission for the signing
//! committee. Every resulting proof still goes through the model's verifier.

use super::{empty_lane, fixture_committee, model};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_model_base::peer::PeerId;
use iroha_sumeragi::{
    availability::{PayloadAuthoring, PayloadBytes},
    crypto::{Signer, SigningError},
    types::{Bitmap, ChainParams},
};
use iroha_sumeragi::{
    crypto::Crypto,
    message::{BlockHeader as CoreHeader, Qc, VoteKind},
    preimage::payload_hash,
    types::{AggregateSignature, Hash32, PublicKey as CoreKey, Signature},
};
use model::{
    NetworkId,
    block::{BlockHeader, SignedBlock},
    parameter::system::SumeragiParameters,
    sumeragi_finality::{
        CertifiedResultScope, CertifiedResultV1, ChainParamsRecord, ExecutionCommitment,
        ExecutionResultCommitment, FinalityValidator, KeyedStateRoot, MAX_FINALITY_BLOCK_BYTES,
        NativeLaneStateProof, SccpFinalityHeaderV1, ScheduleOutcome, ScheduledConfig,
        ScheduledSlot, SumeragiFinalityCheckpoint, SumeragiFinalityProof, SumeragiFinalityVerifier,
        authenticated_genesis, pq_beacon, pq_beacon_parameter_v1,
    },
};
use model::{
    account::AccountId,
    block::{
        CommitCertificate,
        builder::BlockBuilder,
        decode_framed_signed_block,
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    isi::{InstructionBox, Log, RegisterPeerWithPop, SetParameter},
    level::Level,
    parameter::{
        CustomParameter, Parameter,
        system::{
            ConsensusFingerprint, ConsensusHandshakeMetadata, SumeragiConsensusMode,
            consensus_metadata,
        },
    },
    sumeragi::epoch::ValidatorEpochContextV1,
    transaction::{FeePaymentIntent, TransactionBuilder, TransactionResultInner},
};
use std::{num::NonZeroU64, time::Duration};

// The signed portable checkpoints and KAGEMUSHA Load captures share this
// fixture genesis context. A new deployment recommendation must not change
// their network IDs, receipts or quorum signatures. Extension tests supply
// the context of their own signed genesis explicitly.
const FIXTURE_NEXUS_AMX_CONTEXT_HASH: [u8; 32] = [
    0xdb, 0xa9, 0xe1, 0x46, 0xd0, 0x52, 0xc9, 0x0c, 0xa0, 0x6d, 0x00, 0xae, 0xd0, 0x3a, 0x56, 0x33,
    0x8a, 0x42, 0xbe, 0x80, 0xaf, 0x3c, 0xf9, 0x9e, 0x6b, 0x23, 0x3f, 0x59, 0x4c, 0x39, 0xd1, 0x33,
];

// Only fixed public fixture keys enter this signer; it is never deployment custody.
pub(super) struct FixtureSigner<'a> {
    pub(super) public: CoreKey,
    pub(super) key: &'a KeyPair,
}
impl Signer for FixtureSigner<'_> {
    fn public_key(&self) -> &CoreKey {
        &self.public
    }
    fn sign(&self, preimage: &[u8]) -> Result<Signature, SigningError> {
        if self.key.algorithm() == Algorithm::MlDsa {
            let sig = iroha_crypto::consensus_sign_mldsa(self.key.private_key(), preimage)
                .map_err(|_| SigningError::Refused)?;
            return Signature::from_mldsa(sig.payload()).ok_or(SigningError::Refused);
        }
        iroha_crypto::bls::consensus::sign_preimage(self.key.private_key(), preimage)
            .map(Signature)
            .map_err(|_| SigningError::Refused)
    }
}

/// A deterministic signed genesis and genuine exact-quorum native proof chain for tests.
///
/// Certifying supplied results is not World execution or monetary qualification. The public
/// fixed fixture keys must never be used as a deployment's trust root or signing credentials.
#[derive(Clone)]
pub struct NativeFinalityFixture {
    genesis: SignedBlock,
    first: SumeragiFinalityProof,
    pub(super) tip: SumeragiFinalityProof,
    pub(super) keys: Vec<KeyPair>,
    pub(super) validators: Vec<FinalityValidator>,
    pub(super) epoch: ValidatorEpochContextV1,
    pub(super) params: ChainParamsRecord,
    pub(super) verifier: SumeragiFinalityVerifier,
    chain_id: String,
}

impl Default for NativeFinalityFixture {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeFinalityFixture {
    /// Construct a genesis prefix and one real three-of-four native H2 certificate.
    #[must_use]
    pub fn new() -> Self {
        let mut fixture = Self::start("portable-native-fixture");
        let block = fixture.block_with_submitted_work(fixture.next_header());
        fixture.certify(block);
        fixture
    }

    /// Construct an independently signed explicit-parameter genesis and genuine H2 certificate.
    /// Fixed public fixture keys and synthetic execution results grant no runtime authority.
    #[must_use]
    pub fn new_with_explicit_parameters() -> Self {
        let mut fixture = Self::start_with_explicit_parameters("portable-native-fixture");
        let block = fixture.block_with_submitted_work(fixture.next_header());
        fixture.certify(block);
        fixture
    }

    /// Start at a signed global genesis containing every explicit chain parameter.
    /// This fixture owner leaves H2 available for the caller's submitted work.
    #[must_use]
    pub fn start_with_explicit_parameters(chain_id: &str) -> Self {
        Self::start_with_mode_and_scope_parameters(
            chain_id,
            SumeragiConsensusMode::Permissioned,
            model::block::consensus::SumeragiRootScope::Global,
            true,
        )
    }

    /// Start at deterministic signed genesis for a separately selected fixture chain label.
    /// The result-only H1 prefix alone does not authenticate genesis execution outputs.
    #[must_use]
    pub fn start(chain_id: &str) -> Self {
        Self::start_with_mode(chain_id, SumeragiConsensusMode::Permissioned)
    }

    /// Start a permissioned signed genesis at the explicitly selected millisecond.
    ///
    /// The original transaction is authored one millisecond earlier, before either
    /// signature is created. Supplied later execution results remain synthetic.
    /// # Panics
    /// Panics when the selected genesis time is zero or cannot have a successor.
    #[must_use]
    pub fn start_at(chain_id: &str, genesis_time_ms: u64) -> Self {
        Self::start_with_suite(
            chain_id,
            genesis_time_ms,
            Algorithm::BlsNormal,
            Algorithm::Ed25519,
        )
    }

    /// Author native ML-DSA-65 availability, votes and commit proofs from H1.
    #[must_use]
    pub fn start_pq_at(chain_id: &str, genesis_time_ms: u64) -> Self {
        Self::start_with_suite(
            chain_id,
            genesis_time_ms,
            Algorithm::MlDsa,
            Algorithm::MlDsa,
        )
    }
    /// Author a deterministic-height native ML-DSA-65 fixture.
    #[must_use]
    pub fn start_pq(chain_id: &str) -> Self {
        Self::start_pq_at(chain_id, 1)
    }

    /// Start an NPoS genesis with ML-DSA-65 signatures and the current BLS
    /// epoch beacon requirement. This fixture does not produce a selection pulse.
    #[must_use]
    pub fn start_mldsa_npos(chain_id: &str) -> Self {
        Self::start_with_genesis_inputs(
            chain_id,
            SumeragiConsensusMode::Npos,
            model::block::consensus::SumeragiRootScope::Global,
            None,
            model::parameter::system::SumeragiNposParameters::default(),
            4,
            None,
            Vec::new(),
            1,
            Algorithm::MlDsa,
            Algorithm::MlDsa,
        )
    }

    /// Start a four-seat Global ML-DSA-65 NPoS fixture with H2 available for
    /// a signed freeze marker. The four-height epoch is signed in both policies.
    /// The fixture does not authorize a production beacon or execute World.
    ///
    /// # Panics
    /// Panics for an empty chain label or invalid signed fixture parameters.
    #[must_use]
    pub fn start_pq_beacon(chain_id: &str) -> Self {
        Self::start_pq_beacon_with_seats(chain_id, 4)
    }

    /// Sign the same H2 freeze fixture for any supported voting committee.
    /// The selected seat count is also the signed NPoS election ceiling.
    ///
    /// # Panics
    /// Panics for an invalid committee size, chain label or signed policy.
    #[must_use]
    pub fn start_pq_beacon_with_seats(chain_id: &str, seats: usize) -> Self {
        assert!(iroha_model_base::topology::is_valid_committee_size(seats));
        let parameters = model::parameter::system::SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(4).unwrap(),
            max_validators: u32::try_from(seats).unwrap(),
            finality_margin_blocks: 1,
            evidence_horizon_blocks: 4,
            activation_lag_blocks: 1,
            slashing_delay_blocks: 4,
            ..Default::default()
        };
        parameters.validate().unwrap();
        let fixture = Self::start_with_genesis_inputs(
            chain_id,
            SumeragiConsensusMode::Npos,
            model::block::consensus::SumeragiRootScope::Global,
            Some(parameters.epoch_length_blocks),
            parameters,
            seats,
            None,
            vec![SetParameter::new(Parameter::Custom(pq_beacon_parameter_v1())).into()],
            1,
            Algorithm::MlDsa,
            Algorithm::MlDsa,
        );
        assert_eq!(fixture.epoch.authorization.first_height, 1);
        assert_eq!(fixture.epoch.authorization.last_height, 4);
        assert_eq!(
            fixture.verifier.initial_chain_parameters().unwrap(),
            fixture.params
        );
        fixture
    }

    /// Build a signed Global NPoS fixture with a full founding XMSS roster.
    /// Keep all short browser-replay fixtures within the first epoch.
    ///
    /// # Panics
    /// Panics on an invalid test roster or native genesis construction failure.
    #[must_use]
    pub fn start_pq_xmss_at(chain_id: &str, genesis_time_ms: u64, keys: &[[u8; 40]]) -> Self {
        Self::start_xmss_at(chain_id, genesis_time_ms, keys, Vec::new())
    }

    /// Sign the PQ beacon selection and XMSS credentials in one ML-DSA NPoS genesis.
    ///
    /// # Panics
    /// Panics on an invalid test roster or native genesis construction failure.
    #[must_use]
    pub fn start_pq_beacon_xmss_at(
        chain_id: &str,
        genesis_time_ms: u64,
        keys: &[[u8; 40]],
    ) -> Self {
        Self::start_xmss_at(
            chain_id,
            genesis_time_ms,
            keys,
            vec![SetParameter::new(Parameter::Custom(pq_beacon_parameter_v1())).into()],
        )
    }

    fn start_xmss_at(
        chain_id: &str,
        genesis_time_ms: u64,
        keys: &[[u8; 40]],
        mut extra: Vec<InstructionBox>,
    ) -> Self {
        let parameters = model::parameter::system::SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(16).unwrap(),
            max_validators: u32::try_from(keys.len()).unwrap(),
            finality_margin_blocks: 1,
            evidence_horizon_blocks: 16,
            activation_lag_blocks: 1,
            slashing_delay_blocks: 16,
            ..Default::default()
        };
        parameters.validate().unwrap();
        let xmss = model::sumeragi_finality::xmss_parameter_v1(keys).unwrap();
        extra.push(SetParameter::new(Parameter::Custom(xmss)).into());
        Self::start_with_genesis_inputs(
            chain_id,
            SumeragiConsensusMode::Npos,
            model::block::consensus::SumeragiRootScope::Global,
            Some(parameters.epoch_length_blocks),
            parameters,
            keys.len(),
            None,
            extra,
            genesis_time_ms,
            Algorithm::MlDsa,
            Algorithm::MlDsa,
        )
    }

    /// Build a beacon round for this fixture's exact native instance and incumbent.
    ///
    /// # Panics
    /// Panics if the committee, voting suite or epoch is ineligible for a round.
    #[must_use]
    pub fn pq_beacon_round(&self) -> pq_beacon::RoundV1 {
        pq_beacon::RoundV1::new(self.verifier.instance().0, &self.epoch).unwrap()
    }

    pub(in super::super) fn start_with_suite(
        chain_id: &str,
        genesis_time_ms: u64,
        suite: Algorithm,
        genesis_suite: Algorithm,
    ) -> Self {
        assert!(genesis_time_ms > 0 && genesis_time_ms < u64::MAX);
        Self::start_with_genesis_inputs(
            chain_id,
            SumeragiConsensusMode::Permissioned,
            model::block::consensus::SumeragiRootScope::Global,
            None,
            model::parameter::system::SumeragiNposParameters::default(),
            4,
            None,
            Vec::new(),
            genesis_time_ms,
            suite,
            genesis_suite,
        )
    }

    /// Start a signed genesis with the explicitly selected consensus policy.
    /// All certificates are genuine native BLS; supplied execution results remain synthetic.
    #[must_use]
    pub fn start_with_mode(chain_id: &str, mode: SumeragiConsensusMode) -> Self {
        Self::start_with_mode_and_scope(
            chain_id,
            mode,
            model::block::consensus::SumeragiRootScope::Global,
        )
    }

    /// Start a permissioned signed genesis with an explicit immutable root scope.
    /// Certificates use the resulting native instance; synthetic results do not execute World.
    #[must_use]
    pub fn start_with_scope(
        chain_id: &str,
        scope: model::block::consensus::SumeragiRootScope,
    ) -> Self {
        Self::start_with_mode_and_scope(chain_id, SumeragiConsensusMode::Permissioned, scope)
    }

    fn start_with_mode_and_scope(
        chain_id: &str,
        mode: SumeragiConsensusMode,
        root_scope: model::block::consensus::SumeragiRootScope,
    ) -> Self {
        Self::start_with_mode_and_scope_parameters(chain_id, mode, root_scope, false)
    }

    fn start_with_mode_and_scope_parameters(
        chain_id: &str,
        mode: SumeragiConsensusMode,
        root_scope: model::block::consensus::SumeragiRootScope,
        explicit_parameters: bool,
    ) -> Self {
        Self::start_with_selected_npos_parameters(
            chain_id,
            mode,
            root_scope,
            explicit_parameters,
            model::parameter::system::SumeragiNposParameters::default(),
            4,
        )
    }

    /// Start a permissioned Global genesis that signs `nexus_amx_context_hash` and appends
    /// `extra` signed genesis instructions (for example a lane policy). The fixed public
    /// fixture keys and synthetic results grant no runtime authority.
    #[must_use]
    pub fn start_with_genesis_extension(
        chain_id: &str,
        nexus_amx_context_hash: [u8; 32],
        extra: Vec<InstructionBox>,
    ) -> Self {
        Self::start_with_genesis_inputs(
            chain_id,
            SumeragiConsensusMode::Permissioned,
            model::block::consensus::SumeragiRootScope::Global,
            None,
            model::parameter::system::SumeragiNposParameters::default(),
            4,
            Some(nexus_amx_context_hash),
            extra,
            1,
            Algorithm::BlsNormal,
            Algorithm::Ed25519,
        )
    }

    pub(super) fn start_with_selected_npos_parameters(
        chain_id: &str,
        mode: SumeragiConsensusMode,
        root_scope: model::block::consensus::SumeragiRootScope,
        explicit_parameters: bool,
        npos_parameters: model::parameter::system::SumeragiNposParameters,
        committee_seats: usize,
    ) -> Self {
        Self::start_with_genesis_inputs(
            chain_id,
            mode,
            root_scope,
            explicit_parameters.then(|| SumeragiParameters::default().epoch_length_blocks),
            npos_parameters,
            committee_seats,
            None,
            Vec::new(),
            1,
            Algorithm::BlsNormal,
            Algorithm::Ed25519,
        )
    }

    // Derive the same public fixture identities for genesis and signed ceremony rows.
    pub(in super::super) fn validator_signers(
        committee_seats: usize,
        suite: Algorithm,
    ) -> Vec<KeyPair> {
        assert!(iroha_model_base::topology::is_valid_committee_size(
            committee_seats
        ));
        let mut keys: Vec<_> = (1..=committee_seats)
            .map(|seed| {
                // Keep validator test keys disjoint from public account, execution
                // certificate and independent application-witness fixtures.
                let seed = if suite == Algorithm::MlDsa {
                    seed + 208
                } else {
                    seed
                };
                KeyPair::from_seed(vec![u8::try_from(seed).unwrap(); 32], suite)
            })
            .collect();
        keys.sort_by_key(|key| key.public_key().try_to_bytes().unwrap().1.to_vec());
        keys
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with_genesis_inputs(
        chain_id: &str,
        mode: SumeragiConsensusMode,
        root_scope: model::block::consensus::SumeragiRootScope,
        explicit_epoch_length: Option<NonZeroU64>,
        npos_parameters: model::parameter::system::SumeragiNposParameters,
        committee_seats: usize,
        nexus_amx_context_hash: Option<[u8; 32]>,
        extra: Vec<InstructionBox>,
        genesis_time_ms: u64,
        suite: Algorithm,
        genesis_suite: Algorithm,
    ) -> Self {
        assert!(!chain_id.is_empty(), "fixture chain label must be selected");
        let keys = Self::validator_signers(committee_seats, suite);
        let validators: Vec<_> = keys
            .iter()
            .map(|key| FinalityValidator {
                public_key: key.public_key().clone(),
                proof_of_possession: iroha_crypto::consensus_pop_prove(key.private_key()).unwrap(),
            })
            .collect();
        let authority = KeyPair::from_seed(vec![41; 32], genesis_suite);
        let metadata = ConsensusHandshakeMetadata {
            mode,
            block_cadence_ms: NonZeroU64::new(1000).unwrap(),
            wire_protocol_version: u32::from(model::sumeragi::PROTOCOL_VERSION),
            consensus_fingerprint: ConsensusFingerprint::new([0x71; 32]),
            sumeragi_context: model::block::consensus::SumeragiGenesisContextParameters {
                root_scope,
                nexus_amx_context_hash: nexus_amx_context_hash
                    .unwrap_or(FIXTURE_NEXUS_AMX_CONTEXT_HASH),
                ..model::block::consensus::SumeragiGenesisContextParameters::recommended()
            },
        };
        let mut instructions: Vec<InstructionBox> = validators
            .iter()
            .map(|validator| {
                RegisterPeerWithPop::new(
                    PeerId::new(validator.public_key.clone()),
                    validator.proof_of_possession.clone(),
                )
                .into()
            })
            .collect();
        instructions.push(
            SetParameter::new(Parameter::Custom(CustomParameter::new(
                consensus_metadata::handshake_meta_id(),
                iroha_primitives::json::Json::new(metadata),
            )))
            .into(),
        );
        if mode == SumeragiConsensusMode::Npos {
            instructions.push(
                SetParameter::new(Parameter::Custom(npos_parameters.into_custom_parameter()))
                    .into(),
            );
        }
        let mut params = ChainParamsRecord::from_core(&ChainParams::default());
        if let Some(length) = explicit_epoch_length {
            let mut parameters = SumeragiParameters::default();
            assert_eq!(ChainParamsRecord::from_parameters(&parameters), params);
            parameters.epoch_length_blocks = length;
            params = ChainParamsRecord::from_parameters(&parameters);
            instructions.extend(
                parameters
                    .parameters()
                    .map(|parameter| SetParameter::new(Parameter::Sumeragi(parameter)).into()),
            );
        }
        instructions.extend(extra);
        let mut tx = TransactionBuilder::new_genesis(
            AccountId::new(authority.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        tx.set_creation_time(Duration::from_millis(genesis_time_ms - 1));
        let tx = tx
            .with_instructions(instructions)
            .sign(authority.private_key());
        let genesis =
            SignedBlock::try_genesis(vec![tx], authority.private_key(), None, None).unwrap();
        let epoch = authenticated_genesis(&genesis)
            .map(|genesis| genesis.into_parts().0)
            .unwrap();
        let mut block = genesis.clone();
        Self::install_network_results(&mut block, vec![Ok(Vec::new())]);
        let result = Self::certified_result(
            &block,
            Self::result(&block, &epoch, params),
            root_scope.into(),
        );
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![],
            vec![],
            result.preimage().unwrap(),
            vec![],
        )));
        let first = SumeragiFinalityProof {
            block_header: block.header(),
            block_wire: block.encode_wire().unwrap(),
            committee: validators.clone(),
        };
        let mut verifier =
            SumeragiFinalityVerifier::new(&genesis, chain_id, validators.clone()).unwrap();
        verifier.verify(&first).unwrap();
        Self {
            genesis,
            first: first.clone(),
            tip: first,
            keys,
            validators,
            epoch,
            params,
            verifier,
            chain_id: chain_id.into(),
        }
    }

    /// Scope retained by the independently selected signed-genesis verifier.
    #[must_use]
    pub const fn root_scope(&self) -> model::block::consensus::SumeragiRootScope {
        self.verifier.root_scope()
    }

    // Synthetic execution fixtures have no SCCP initialization. Their inactive X still binds
    // the actual block time/height and exact result network; genuine QCs sign the full result.
    fn certified_result(
        block: &SignedBlock,
        body: ExecutionResultCommitment,
        scope: CertifiedResultScope,
    ) -> CertifiedResultV1 {
        let header = SccpFinalityHeaderV1::inactive(
            *body.schedule.current.network_id.as_bytes(),
            block.header().height().get(),
            u64::try_from(block.header().creation_time().as_millis()).unwrap(),
        )
        .unwrap();
        CertifiedResultV1::new(header, body, scope).unwrap()
    }

    /// Exact genesis-derived network identity selected by this fixture.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        NetworkId::from_genesis_hash(self.genesis.hash())
    }
    /// Independently selected chain label used for native instance derivation.
    #[must_use]
    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }
    /// Original signed genesis without a result-only certificate.
    #[must_use]
    pub fn genesis(&self) -> &SignedBlock {
        &self.genesis
    }
    /// Original height-one proof, required when constructing a full prefix.
    #[must_use]
    pub fn genesis_proof(&self) -> &SumeragiFinalityProof {
        &self.first
    }
    /// Last exact proof authenticated by the fixture's retained verifier.
    #[must_use]
    pub fn latest(&self) -> &SumeragiFinalityProof {
        &self.tip
    }
    /// Independent verifier retained at this fixture's authenticated tip.
    #[must_use]
    pub fn verifier(&self) -> SumeragiFinalityVerifier {
        self.verifier.clone()
    }
    /// Complete canonical checkpoint exported from the retained authenticated prefix.
    #[must_use]
    pub fn checkpoint(&self) -> SumeragiFinalityCheckpoint {
        self.verifier.export_checkpoint(&self.tip).unwrap()
    }
    /// Exact next Iroha header; caller-supplied payloads must preserve these parent coordinates.
    #[must_use]
    pub fn next_header(&self) -> BlockHeader {
        BlockHeader::new(
            NonZeroU64::new(self.tip.height() + 1).unwrap(),
            Some(self.tip.block_header.hash()),
            None,
            self.tip.block_header.creation_time_ms + 1,
            0,
        )
    }

    /// Build nonempty, originally signed work for structural proof/custody tests.
    ///
    /// The transaction uses this fixture's network and is signed one millisecond before
    /// the supplied original proposal time, preserving the reviewed height-two fixture.
    /// Its success row is explicitly synthetic: this helper executes no World transition
    /// and grants no monetary or business-execution qualification. Certify the returned
    /// block only after its intended witness is selected, using the original fixture quorum.
    ///
    /// # Panics
    /// Panics if the proposal time is zero and cannot follow the submitted work.
    #[must_use]
    pub fn block_with_submitted_work(&self, header: BlockHeader) -> SignedBlock {
        let signer = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
        let mut tx = TransactionBuilder::new(
            self.network_id(),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(vec![], None),
        );
        tx.set_creation_time(Duration::from_millis(
            header
                .creation_time_ms
                .checked_sub(1)
                .expect("proposal follows submitted work"),
        ));
        let tx = tx
            .with_instructions([Log::new(Level::INFO, "fixture submitted work".into())])
            .sign(signer.private_key());
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(tx);
        let mut block = builder.build(model::block::BlockSignatures::default());
        Self::install_network_results(&mut block, vec![Ok(Vec::new())]);
        block
    }

    /// Install explicit synthetic network outputs for codec/verifier tests.
    /// This does not execute the transaction instructions or transfer any assets.
    pub fn install_network_results(block: &mut SignedBlock, results: Vec<TransactionResultInner>) {
        Self::install_transaction_results(block, results.into_iter().map(Into::into));
    }

    /// Install complete synthetic results, including optional Nexus fee receipts.
    /// This does not perform execution or move any funds.
    ///
    /// # Panics
    /// Panics if a result cannot be attached within the fixture's block limits.
    pub fn install_transaction_results(
        block: &mut SignedBlock,
        results: impl IntoIterator<Item = model::transaction::TransactionResult>,
    ) {
        let outputs = results
            .into_iter()
            .enumerate()
            .map(|(index, result)| {
                ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                    input_index: index.try_into().unwrap(),
                    result,
                    completions: vec![],
                })
            })
            .collect();
        block
            .set_execution_outputs(
                outputs,
                0,
                std::collections::BTreeMap::default(),
                vec![],
                model::nexus::AxtPolicySnapshot::default(),
                std::collections::BTreeSet::default(),
                &ExecutionOutputLimits {
                    max_outputs: 1024,
                    max_output_bytes: 16 * 1024 * 1024,
                    max_total_output_bytes: 32 * 1024 * 1024,
                    max_executed_wire_bytes: MAX_FINALITY_BLOCK_BYTES as u64,
                },
            )
            .unwrap();
    }

    /// Certify one caller-supplied synthetic result block with the real native exact-quorum QC.
    /// No World execution, monetary-policy verification or committee-transition claim is made.
    ///
    /// # Panics
    /// Panics if the block does not extend the fixture's exact tip or violates native proof rules.
    pub fn certify(&mut self, block: SignedBlock) -> SumeragiFinalityProof {
        let result = Self::result(&block, &self.epoch, self.params);
        self.certify_result(block, &result)
    }

    /// Include the supplied B−2 marker in the native header before authoring
    /// availability and signing the CommitQC. The beacon reader must still
    /// verify the marker and the complete freeze against the resulting proof.
    ///
    /// # Panics
    /// Panics for an ineligible round, wrong height, oversized control witness
    /// or invalid successor of this fixture's authenticated tip.
    pub fn certify_beacon_freeze(
        &mut self,
        block: SignedBlock,
        marker: &[u8],
    ) -> SumeragiFinalityProof {
        assert_eq!(
            block.header().height().get(),
            self.pq_beacon_round().boundary() - 2
        );
        let witness = iroha_sumeragi::types::ControlWitness::try_from_slice(marker).unwrap();
        let result = Self::result(&block, &self.epoch, self.params);
        self.certify_result_with_control(block, &result, witness)
    }

    /// Certify an explicit synthetic ordered event stream with a genuine native QC.
    /// This helper executes no World transition; Core must separately test that
    /// only successful execution emits its system events and rollback removes them.
    ///
    /// # Panics
    /// Panics if the block is not the exact fixture successor or violates proof rules.
    pub fn certify_with_events(
        &mut self,
        block: SignedBlock,
        events: &[model::events::EventBox],
    ) -> SumeragiFinalityProof {
        let tree: iroha_crypto::MerkleTree<model::events::EventBox> =
            events.iter().map(HashOf::new).collect();
        let mut result = Self::result(&block, &self.epoch, self.params);
        result.execution.event_commitment = tree.commitment();
        result.validate().unwrap();
        self.certify_result(block, &result)
    }

    /// Certify an explicitly synthetic complete-World root for portable reader tests.
    /// This helper executes no World transition and grants no monetary authority.
    ///
    /// # Panics
    /// Panics if the block is not the exact fixture successor or violates proof rules.
    pub fn certify_with_world_root(
        &mut self,
        block: SignedBlock,
        world_root: impl Into<KeyedStateRoot>,
    ) -> SumeragiFinalityProof {
        let parent = self.verifier.verify_retained_decision(&self.tip).unwrap();
        let mut result = Self::result(&block, &self.epoch, self.params);
        result.execution.parent_world_state_root = parent.execution().world_state_root;
        result.execution.world_state_root = world_root.into();
        result.validate().unwrap();
        self.certify_result(block, &result)
    }

    /// Certify explicit synthetic ordinary writes with their mandatory native lane-state proof.
    /// The complete witness is checked and its exact scratch capacity admitted before signing.
    /// This helper executes no World transition and grants no monetary authority.
    ///
    /// # Panics
    /// Panics on a malformed witness, a foreign lane commitment, or a non-successor block.
    pub fn certify_with_witness(
        &mut self,
        block: SignedBlock,
        witness: &model::block::consensus::ExecWitness,
    ) -> SumeragiFinalityProof {
        let scratch = NativeLaneStateProof::scratch_bytes(witness.writes.len()).unwrap();
        let proof = NativeLaneStateProof::from_witness(
            witness,
            &iroha_allocation::AllocationBudget::new(scratch),
        )
        .unwrap();
        let root = proof.computed_root().unwrap();
        assert!(proof.verify(self.network_id(), block.header().height().get(), root));
        let result = Self::result_with_lane_proof(&block, &self.epoch, self.params, proof, root);
        self.certify_result(block, &result)
    }

    pub(super) fn certify_result(
        &mut self,
        block: SignedBlock,
        result: &ExecutionResultCommitment,
    ) -> SumeragiFinalityProof {
        self.certify_result_with_control(
            block,
            result,
            iroha_sumeragi::types::ControlWitness::empty(),
        )
    }

    pub(super) fn certify_result_with_control(
        &mut self,
        mut block: SignedBlock,
        result: &ExecutionResultCommitment,
        control_witness: iroha_sumeragi::types::ControlWitness,
    ) -> SumeragiFinalityProof {
        assert_eq!(block.header().height().get(), self.tip.height() + 1);
        assert_eq!(
            block.header().prev_block_hash(),
            Some(self.tip.block_header.hash())
        );
        assert!(block.commit_certificate().is_none());
        let result = Self::certified_result(&block, result.clone(), self.root_scope().into());
        let parent = self.verifier.verify_retained_decision(&self.tip).unwrap();
        let (crypto, committee) = fixture_committee(&self.validators);
        let ScheduledSlot::Ready(scheduled) = &parent.commitment().schedule.next else {
            panic!("fixture parent has no authenticated successor authority");
        };
        assert_eq!(scheduled.height, block.header().height().get());
        let config = scheduled.height_config().unwrap();
        assert_eq!(config.committee, committee);
        let signer = FixtureSigner {
            public: committee.members()[0].clone(),
            key: &self.keys[0],
        };
        // Admit the original proposal backing before serialization, then author its exact
        // signed RS16 table using the independently selected fixture height configuration.
        let budget = AllocationBudget::new(128 * 1024 * 1024);
        let payload_len = block.resultless_proposal_wire_len().unwrap();
        let mut bytes = ChargedBuffer::new(payload_len, &budget).unwrap();
        for _ in 0..payload_len {
            bytes.push_reserved(0);
        }
        let mut destination = bytes.as_mut_slice();
        block
            .write_resultless_proposal_wire(&mut destination)
            .unwrap();
        assert!(destination.is_empty());
        let payload = PayloadBytes::from_charged(bytes, &budget)
            .unwrap_or_else(|_| panic!("fixture proposal shared owner admission"));
        let header = CoreHeader {
            instance: self.verifier.instance(),
            epoch: config.epoch.id,
            height: block.header().height().get(),
            origin_view: block.header().view_change_index(),
            parent_hash: parent.core_hash(),
            parent_result: parent.result(),
            payload_hash: payload_hash(&crypto, payload.as_slice()),
            availability_digest: Hash32::ZERO,
            payload_len: payload_len.try_into().unwrap(),
            proposer: 0,
            skipped_leaders: vec![],
            control_witness,
        };
        let authored = PayloadAuthoring::new(header, payload)
            .complete(self.verifier.instance(), &config, &budget, &crypto, &signer)
            .unwrap_or_else(|_| panic!("genuine fixture availability authoring"));
        let header = authored.body.header();
        let quorum = self.keys.len() - (self.keys.len() - 1) / 3;
        let seats: Vec<_> = (0..u32::try_from(quorum).unwrap()).collect();
        let mut qc = Qc {
            kind: VoteKind::Commit,
            instance: header.instance,
            epoch: header.epoch,
            height: header.height,
            view: header.origin_view,
            block_hash: header.hash(&crypto),
            result: result.result().unwrap(),
            signers: Bitmap::new(self.keys.len()),
            agg_sig: AggregateSignature([0; 96]),
        };
        self.sign_commit(&crypto, &mut qc, &seats);
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            norito::encode_canonical(header).unwrap(),
            norito::encode_canonical(&qc).unwrap(),
            result.preimage().unwrap(),
            norito::encode_canonical(authored.body.availability()).unwrap(),
        )));
        let proof = SumeragiFinalityProof {
            block_header: block.header(),
            block_wire: block.encode_wire().unwrap(),
            committee: self.validators.clone(),
        };
        self.verifier.verify(&proof).unwrap();
        self.tip = proof.clone();
        proof
    }

    // One signature of each selected seat over the vote of this certificate.
    fn sign_commit(&self, crypto: &impl Crypto, qc: &mut Qc, seats: &[u32]) {
        qc.signers = Bitmap::from_indices(self.keys.len(), seats.iter().copied()).unwrap();
        let shares: Vec<_> = seats
            .iter()
            .map(|seat| {
                let key = &self.keys[usize::try_from(*seat).unwrap()];
                let public = CoreKey::new(key.public_key().to_bytes().1.to_vec()).unwrap();
                FixtureSigner { key, public }.sign(&qc.preimage()).unwrap()
            })
            .collect();
        qc.agg_sig = crypto.aggregate(&shares).unwrap();
    }

    /// Certify one retained decision again with the Commit votes of another view.
    /// Nodes can keep different valid certificates of one block. The block, its
    /// header, its result and its availability stay the same.
    ///
    /// # Panics
    /// Panics if the proof is not a successor in this fixture's authenticated prefix
    /// or the selected seats, in ascending order, are not an exact quorum.
    #[must_use]
    pub fn certify_in_view(
        &self,
        proof: &SumeragiFinalityProof,
        view: u64,
        seats: &[u32],
    ) -> SumeragiFinalityProof {
        let mut block = decode_framed_signed_block(&proof.block_wire).unwrap();
        let original = block.commit_certificate().unwrap();
        let mut qc: Qc = norito::decode_canonical(original.commit_qc()).unwrap();
        qc.view = view;
        let (crypto, _) = fixture_committee(&self.validators);
        self.sign_commit(&crypto, &mut qc, seats);
        let certificate = CommitCertificate::from_untrusted_parts(
            original.consensus_header().to_vec(),
            norito::encode_canonical(&qc).unwrap(),
            original.result_preimage().to_vec(),
            original.availability().to_vec(),
        );
        block.set_commit_certificate(Some(certificate));
        let mut other = proof.clone();
        other.block_wire = block.encode_wire().unwrap();
        self.verifier.verify_retained_decision(&other).unwrap();
        other
    }

    fn result(
        block: &SignedBlock,
        epoch: &ValidatorEpochContextV1,
        params: ChainParamsRecord,
    ) -> ExecutionResultCommitment {
        let (native_lanes, ordinary_root) =
            empty_lane::build(epoch.network_id, block.header().height().get());
        Self::result_with_lane_proof(block, epoch, params, native_lanes, ordinary_root)
    }

    fn result_with_lane_proof(
        block: &SignedBlock,
        epoch: &ValidatorEpochContextV1,
        params: ChainParamsRecord,
        native_lanes: NativeLaneStateProof,
        ordinary_root: Hash,
    ) -> ExecutionResultCommitment {
        let height = block.header().height().get();
        let (len, hash) = block.executed_block_wire_identity().unwrap();
        let slot = |height| {
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: epoch.clone(),
                params,
            })
        };
        ExecutionResultCommitment::new(
            height,
            ExecutionCommitment {
                parent_state_root: Hash::new(b"fixture parent"),
                post_state_root: ordinary_root,
                ordinary_writes_root: ordinary_root,
                parent_world_state_root: Hash::new(b"fixture parent world").into(),
                world_state_root: Hash::new(b"fixture world").into(),
                event_commitment: None,
                executed_block_wire_len: len,
                executed_block_wire_hash: hash,
                transaction_input_commitment: block.network_input_merkle_commitment(),
                transaction_output_commitment: block.output_merkle_commitment(),
            },
            ScheduleOutcome {
                height,
                current: epoch.clone(),
                boundary: None,
                next: slot(height + 1),
                after_next: slot(height + 2),
            },
            None,
            native_lanes,
        )
        .unwrap()
    }
}
