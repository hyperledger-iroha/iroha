//! Contiguous Global execution finality with a second, independent ML-DSA-65 quorum.
//!
//! The verifier starts with the original signed genesis and one independently selected
//! ML-DSA-65 key per native validator in consensus order. Each boundary's incumbent
//! quorum authorizes the complete ordered key assignment for the next native epoch.
//! Every successor still needs the original Sumeragi CommitQC, availability proof,
//! parent, execution result and schedule checks. A native checkpoint alone cannot seed
//! this verifier. A signing validator must also require the same locally executed
//! decision, independently approve the next key assignment and sign once per height.
//!
//! The explicitly pinned Taira migration verifies the original BLS history without
//! attributing execution votes to it. Its last BLS decision selects the first native
//! ML-DSA epoch. That decision seeds a separate execution transcript. Every height
//! in the new epoch and beyond requires both quorums, including its first height.
//!
//! V1 signs the 48-byte SHA3-384 digest directly with the empty ML-DSA context.
//! The transcript below uses little-endian u64 integers, fixed-width hashes, and a
//! u64 byte length before each variable field. It binds the entire executed wire,
//! native header and result preimage. Valid node-local QC and availability witnesses
//! may differ for one decision, so they are verified separately at every read.

use super::pq_beacon::{FrozenV1, OutcomeV1, RoundV1};
use crate::sumeragi::epoch::BeaconEpochBindingV1;
use iroha_crypto::{Algorithm, CryptoOperation, PublicKey, Signature};
use iroha_model_base::topology::is_valid_committee_size;
use iroha_sumeragi::types::quorum;
use sha3::{Digest, Sha3_384};
use std::sync::Arc;

use super::{
    FinalityError, FinalityReadError, FinalityValidator, SumeragiFinalityProof,
    SumeragiFinalityVerifier, VerifiedSumeragiBlock, malformed, need,
    taira_history::TairaEncodingBoundaryV1,
};
use crate::{
    NetworkId,
    block::{SignedBlock, consensus::SumeragiRootScope},
    parameter::system::ConsensusMode,
    sumeragi::epoch::{VOTING_UPGRADE_VERSION, ValidatorEpochContextV1, ValidatorEpochDecisionV1},
};

const DOMAIN: &[u8] = b"iroha:sumeragi-global-execution:ml-dsa-65:v1\0";
const TAIRA_CUT_DOMAIN: &[u8] = b"iroha:taira-global-execution:ml-dsa-65:activation:v1\0";

/// Sole genesis header hash eligible for the historical Taira testnet policy.
/// A reset requires a separate review of the original signed root.
pub const TAIRA_NETWORK_ID_V1: [u8; 32] = [
    0x49, 0x78, 0xd0, 0xbd, 0x15, 0xfc, 0x32, 0xb8, 0x34, 0x67, 0x2b, 0x27, 0xbb, 0xd8, 0xa0, 0x36,
    0x53, 0xb1, 0xdf, 0x06, 0x0a, 0x1e, 0xee, 0x7e, 0x93, 0x74, 0xd2, 0x9a, 0xf3, 0x88, 0x6d, 0x91,
];

/// Sole chain label for the original Taira testnet migration.
pub const TAIRA_CHAIN_ID_V1: &str = "fc56984b-2be7-431d-840e-21514d1883f0";

/// The unique message for a candidate successor and its proposed key transition.
/// This challenge carries no spending authority.
#[derive(Debug, Clone)]
pub struct PqChallengeV1 {
    message: [u8; 48],
    height: u64,
    network: NetworkId,
    keys: Vec<PublicKey>,
    committee: Vec<FinalityValidator>,
    successor_validators: Option<Vec<PublicKey>>,
}

impl PqChallengeV1 {
    /// Exact ML-DSA-65 input. A successful quorum makes this the new tip digest.
    #[must_use]
    pub const fn message(&self) -> &[u8; 48] {
        &self.message
    }

    /// Native height to which this challenge applies.
    #[must_use]
    pub const fn height(&self) -> u64 {
        self.height
    }

    /// Network derived from the independently selected signed genesis.
    #[must_use]
    pub const fn network_id(&self) -> NetworkId {
        self.network
    }

    /// Incumbent ML-DSA-65 public keys in native slot order.
    #[must_use]
    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }

    /// Authenticated native committee in the same order as [`Self::keys`].
    #[must_use]
    pub fn committee(&self) -> &[FinalityValidator] {
        &self.committee
    }

    /// Exact next native voting keys in the verified boundary's consensus order.
    /// Signing services can enforce independent witness roles before voting.
    /// Ordinary heights carry no successor assignment.
    #[must_use]
    pub fn successor_validators(&self) -> Option<&[PublicKey]> {
        self.successor_validators.as_deref()
    }

    /// Exact number of unique votes required by the native committee geometry.
    #[must_use]
    pub fn quorum(&self) -> usize {
        quorum(self.keys.len())
    }
}

#[derive(Debug, Clone)]
struct Tip {
    parent: [u8; 48],
    digest: [u8; 48],
    // Derived exclusively from the checked native schedule. Neither key assignments
    // nor an untrusted proof for the next height may choose its voting algorithm.
    voting: Algorithm,
    next_voting: Algorithm,
    // Only present on the authenticated boundary. The incumbent remains responsible
    // for that height, including when the original proof is supplied again.
    next_keys: Option<Vec<PublicKey>>,
}

#[derive(Debug, Clone)]
struct TairaMigration {
    // A chain with current-format genesis needs no body encoding transition.
    encoding: Option<TairaEncodingBoundaryV1>,
    activation_height: u64,
    activation_result: [u8; 32],
    authority: PublicKey,
    initial_keys: Vec<PublicKey>,
    // Populated only after the pinned selection and activation have both been
    // verified in order. Never represented as a quorum-authenticated Tip.
    seed: Option<[u8; 48]>,
}

/// A bounded, locally verified prefix with no unverified checkpoint import.
/// The original signed genesis and initial ML-DSA-65 assignments are trust anchors.
#[derive(Debug, Clone)]
pub struct SumeragiPqVerifierV1 {
    native: SumeragiFinalityVerifier,
    network: NetworkId,
    genesis: [u8; 48],
    keys: Vec<PublicKey>,
    tip: Option<Tip>,
    // At most one authenticated table is live, from B−2 through B−1.
    frozen: Option<Arc<FrozenV1>>,
    draw: Option<OutcomeV1>,
    migration: Option<TairaMigration>,
}

impl SumeragiPqVerifierV1 {
    /// Select the original Global genesis, exact chain label and ordered validator keys.
    /// Callers must authenticate the signed genesis and the initial key pairing
    /// independently of any proof publisher.
    ///
    /// # Errors
    /// Invalid genesis or native committee, wrong network or root, bad chain label,
    /// absent ML-DSA support, an ML-DSA roster under a classical genesis signer,
    /// or an incomplete, duplicate or wrong-suite assignment.
    pub fn new(
        genesis: &SignedBlock,
        network: NetworkId,
        chain: &str,
        validators: Vec<FinalityValidator>,
        station: Vec<PublicKey>,
    ) -> Result<Self, FinalityReadError> {
        Self::from_root(genesis, network, chain, validators, station, None)
    }

    /// Select the historical Taira Global NPoS chain and its exact voting handoff.
    ///
    /// Independently authenticate the original genesis, its validator roster,
    /// the last BLS height H, that boundary's native result and the ordered
    /// execution keys for H+1. The result commits the entire target voting roster.
    /// These pins must come from trusted configuration outside the proof stream.
    /// Call [`Self::verify_genesis`], then [`Self::verify`] with no assignments
    /// or votes through H. The first H+1 proof already needs both ML-DSA quorums.
    ///
    /// # Errors
    /// Rejects another chain, network, scope, mode or initial signature suite,
    /// invalid signed genesis, impossible activation or malformed execution pins.
    pub fn new_taira_migration(
        genesis: &SignedBlock,
        network: NetworkId,
        chain: &str,
        validators: Vec<FinalityValidator>,
        activation_height: u64,
        activation_result: [u8; 32],
        execution_keys: Vec<PublicKey>,
    ) -> Result<Self, FinalityReadError> {
        need(
            network.as_bytes() == &TAIRA_NETWORK_ID_V1 && chain == TAIRA_CHAIN_ID_V1,
            "historical voting migration requires the original Taira testnet",
        )?;
        Self::from_root(
            genesis,
            network,
            chain,
            validators,
            execution_keys,
            Some((activation_height, activation_result)),
        )
    }

    /// Select the exact historical Taira archive without interpreting retired
    /// transactions. The independent pins must match the original electorate.
    /// Replay genesis, then use [`Self::verify_taira_archive_step`] through
    /// `encoding.last_archived`. All later decisions require complete current
    /// bodies, including the remaining BLS decisions through activation H.
    ///
    /// # Errors
    /// Rejects a foreign origin, changed electorate, invalid pins or unsupported suite.
    pub fn new_taira_archive(
        proof: &SumeragiFinalityProof,
        network: NetworkId,
        chain: &str,
        validators: Vec<FinalityValidator>,
        encoding: TairaEncodingBoundaryV1,
        activation: (u64, [u8; 32]),
        execution_keys: Vec<PublicKey>,
    ) -> Result<Self, FinalityReadError> {
        need(
            network.as_bytes() == &TAIRA_NETWORK_ID_V1 && chain == TAIRA_CHAIN_ID_V1,
            "Taira archive requires original network and chain",
        )?;
        let (activation_height, activation_result) = activation;
        encoding.validate(
            network,
            encoding.foundation_height,
            encoding.foundation_block,
        )?;
        need(
            encoding.last_archived < activation_height
                && (encoding.last_archived + 1 != activation_height
                    || encoding.current_result == activation_result),
            "Taira encoding boundary conflicts with voting activation",
        )?;
        let origin = super::taira_history::TairaOriginV1::authenticate(proof)?;
        need(
            origin.validators() == validators.as_slice(),
            "Taira archive voter pins differ",
        )?;
        Algorithm::MlDsa
            .require_implementation(CryptoOperation::VerifySignature)
            .map_err(malformed)?;
        validate_keys(&execution_keys, execution_keys.len())?;
        let genesis = Sha3_384::digest(origin.proposal()).into();
        let mut migration = Self::taira_cut(
            &origin.native,
            origin.authority().clone(),
            activation_height,
            activation_result,
            execution_keys,
        )?;
        migration.encoding = Some(encoding);
        Ok(Self {
            native: origin.native,
            network,
            genesis,
            keys: Vec::new(),
            tip: None,
            frozen: None,
            draw: None,
            migration: Some(migration),
        })
    }

    fn taira_cut(
        native: &SumeragiFinalityVerifier,
        authority: PublicKey,
        activation_height: u64,
        activation_result: [u8; 32],
        station: Vec<PublicKey>,
    ) -> Result<TairaMigration, FinalityReadError> {
        let initial = native.initial_epoch();
        // Selection after genesis and preparation each need a complete
        // NPoS interval. Leave room for the first complete target epoch.
        need(
            initial.mode == ConsensusMode::Npos
                && initial.validator_algorithm().map_err(malformed)? == Algorithm::BlsNormal
                && initial
                    .authorization
                    .last_height
                    .checked_add(6)
                    .is_some_and(|first| activation_height >= first)
                && activation_height.checked_add(3).is_some()
                && activation_result != [0; 32],
            "invalid Taira NPoS voting migration or activation pins",
        )?;
        need(
            !station.contains(&authority),
            "Taira execution key reuses the genesis authority",
        )?;
        Ok(TairaMigration {
            encoding: None,
            activation_height,
            activation_result,
            authority,
            initial_keys: station,
            seed: None,
        })
    }

    /// Independently installed Taira archive pins. Current-format chains have none.
    #[must_use]
    pub fn taira_encoding_boundary(&self) -> Option<&TairaEncodingBoundaryV1> {
        self.migration.as_ref()?.encoding.as_ref()
    }

    /// Whether the installed policy requires an archive decision at this height.
    #[must_use]
    pub fn uses_taira_archive(&self, height: u64) -> bool {
        self.taira_encoding_boundary()
            .is_some_and(|pins| (2..=pins.last_archived).contains(&height))
    }

    /// Last historical consensus hash and result. Never a PQ execution vote.
    #[must_use]
    pub fn taira_archive_decision(&self) -> Option<([u8; 32], [u8; 32])> {
        let (height, tip) = self.native.decisions.last_key_value()?;
        (*height <= self.taira_encoding_boundary()?.last_archived)
            .then_some((tip.core_hash.0, tip.result.0))
    }

    /// Extend a pinned archive without manufacturing a typed transaction receipt.
    ///
    /// # Errors
    /// Refuses other deployments, repeats, gaps, broken elections or unverified votes.
    pub fn verify_taira_archive_step(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<(), FinalityReadError> {
        let height = proof.height();
        let pins = self
            .taira_encoding_boundary()
            .filter(|pins| (2..=pins.last_archived).contains(&height))
            .ok_or_else(|| FinalityError("unexpected historical proof".into()))?;
        need(
            height != pins.foundation_height || proof.block_header.hash() == pins.foundation_block,
            "Taira foundation checkpoint differs",
        )?;
        if height == pins.last_archived {
            // Verify the final archived result before publishing any progress.
            let mut staged = self.native.clone();
            super::taira_history::advance(&mut staged, proof)?;
            need(
                staged.decisions.get(&height).is_some_and(|decision| {
                    decision.block_hash == pins.archived_block
                        && decision.result.0 == pins.archived_result
                }),
                "Taira archived decision differs from encoding boundary",
            )?;
            self.native = staged;
            return Ok(());
        }
        super::taira_history::advance(&mut self.native, proof).map(drop)
    }

    // The migration argument is provided only by the network-pinned constructor.
    fn from_root(
        genesis: &SignedBlock,
        network: NetworkId,
        chain: &str,
        validators: Vec<FinalityValidator>,
        station: Vec<PublicKey>,
        cut: Option<(u64, [u8; 32])>,
    ) -> Result<Self, FinalityReadError> {
        need(
            network == NetworkId::from_genesis_hash(genesis.hash())
                && !chain.is_empty()
                && chain.len() <= 1024
                && !chain.chars().any(char::is_control),
            "invalid Global PQ finality network or chain",
        )?;
        Algorithm::MlDsa
            .require_implementation(CryptoOperation::VerifySignature)
            .map_err(malformed)?;
        // The elected target can have a different size from the genesis roster.
        // Its exact slot count is checked against the certified result at H.
        validate_keys(
            &station,
            if cut.is_some() {
                station.len()
            } else {
                validators.len()
            },
        )?;
        let native = SumeragiFinalityVerifier::new(genesis, chain, validators)?;
        need(
            native.root_scope() == SumeragiRootScope::Global
                && native.initial_epoch().network_id == network,
            "PQ finality requires the selected Global genesis",
        )?;
        // Native verification has already authenticated the single authority
        // of every genesis transaction and the block's index-zero signature.
        // A native PQ deployment must use that suite at the root as well.
        // Other deployments can still verify supplemental execution votes.
        if native.initial_epoch().committee.iter().any(|member| {
            member.validator.public_key().try_algorithm().ok() == Some(Algorithm::MlDsa)
        }) {
            need(
                genesis.external_transactions().next().is_some_and(|tx| {
                    tx.authority().single_key_algorithm() == Ok(Algorithm::MlDsa)
                }),
                "native ML-DSA finality requires an ML-DSA genesis authority",
            )?;
        }
        let (keys, migration) = if let Some((activation_height, activation_result)) = cut {
            let authority = genesis
                .external_transactions()
                .next()
                .ok_or_else(|| FinalityError("empty Taira genesis".into()))?
                .bound_authority_witness()
                .map_err(|_| FinalityError("missing Taira genesis authority".into()))?
                .view()
                .single_public_key()
                .map_err(|_| FinalityError("invalid Taira genesis authority".into()))?;
            (
                Vec::new(),
                Some(Self::taira_cut(
                    &native,
                    authority,
                    activation_height,
                    activation_result,
                    station,
                )?),
            )
        } else {
            (station, None)
        };
        let proposal = genesis.canonical_resultless_proposal().map_err(malformed)?;
        let genesis = Sha3_384::digest(proposal.encode_wire().map_err(malformed)?).into();
        Ok(Self {
            native,
            network,
            genesis,
            keys,
            tip: None,
            frozen: None,
            draw: None,
            migration,
        })
    }

    /// Start the prefix with the result-only genesis proof. Its execution becomes
    /// quorum-bound through the first successor. No receipt is issued at height one.
    ///
    /// # Errors
    /// Repeated initialization, a different genesis, or an invalid genesis execution.
    pub fn verify_genesis(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<(), FinalityReadError> {
        need(
            self.tip.is_none() && proof.height() == 1,
            "PQ finality requires exactly one initial genesis proof",
        )?;
        if matches!(&self.native.genesis, super::GenesisOrigin::TairaArchive(_)) {
            need(
                self.authenticated_height().is_none(),
                "Taira genesis was already verified",
            )?;
            let origin = super::taira_history::TairaOriginV1::authenticate(proof)?;
            need(
                origin.validators() == self.native.genesis_committee.as_slice()
                    && <[u8; 48]>::from(Sha3_384::digest(origin.proposal())) == self.genesis,
                "Taira genesis differs from selected archive",
            )?;
            self.native = origin.into_history().native;
            return Ok(());
        }
        if self.migration.is_some() {
            self.verify_native_history(proof)?;
            return Ok(());
        }
        let block = self.check_next(proof)?;
        let digest = self.digest(&block, &self.genesis, &self.keys, None)?;
        self.install(block, digest, None)?;
        Ok(())
    }

    /// Check the complete native successor and derive the exact vote input without
    /// advancing either prefix. Only a boundary requires a full next key assignment.
    ///
    /// # Errors
    /// Missing genesis, a gap or replay, an invalid native proof or key transition.
    pub fn challenge(
        &self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
    ) -> Result<PqChallengeV1, FinalityReadError> {
        self.challenge_with_beacon(proof, next_keys, None)
    }

    /// Check an execution vote against the original public beacon evidence.
    /// The native header commits the draw, so equivalent panels share a vote.
    ///
    /// # Errors
    /// Any ordinary challenge error or missing, surplus or invalid evidence.
    pub fn challenge_with_beacon(
        &self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
        beacon: Option<&[u8]>,
    ) -> Result<PqChallengeV1, FinalityReadError> {
        let (block, message) = self.prepare(proof, next_keys)?;
        self.check_beacon(&block, beacon)?;
        let successor_validators = block
            .commitment()
            .schedule
            .boundary
            .as_ref()
            .map(|boundary| {
                boundary
                    .next
                    .committee
                    .iter()
                    .map(|member| member.validator.public_key().clone())
                    .collect()
            });
        Ok(PqChallengeV1 {
            message,
            height: proof.height(),
            network: self.network,
            keys: self.signing_keys().to_vec(),
            committee: proof.committee.clone(),
            successor_validators,
        })
    }

    /// Authenticate the immediate successor and publish it with its key transition.
    /// Slots are zero-based, strictly increasing and must form an exact quorum.
    /// For the Taira migration only, heights 2 through the pinned BLS boundary
    /// instead require empty votes and no assignments. These return an ordinary
    /// native block without any supplemental execution-quorum claim.
    ///
    /// # Errors
    /// Any challenge refusal or invalid quorum. All refusals leave the prefix intact.
    pub fn verify(
        &mut self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
        votes: &[(u8, Signature)],
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        self.verify_with_beacon(proof, next_keys, votes, None)
    }

    /// Verify native finality and the independent execution quorum together
    /// with precisely the evidence required by the signed epoch. No partial
    /// update is published on a failed opening or key handoff.
    ///
    /// # Errors
    /// Any ordinary successor error or a missing, malformed or surplus sideframe.
    pub fn verify_with_beacon(
        &mut self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
        votes: &[(u8, Signature)],
        beacon: Option<&[u8]>,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        if self
            .taira_activation_height()
            .is_some_and(|height| proof.height() <= height)
        {
            need(
                !self.uses_taira_archive(proof.height())
                    && proof.height() > 1
                    && votes.is_empty()
                    && next_keys.is_none()
                    && beacon.is_none(),
                "historical Taira proofs require native signatures only",
            )?;
            return self.verify_native_history(proof);
        }
        let (block, message) = self.prepare(proof, next_keys)?;
        verify_votes(self.signing_keys(), &message, votes)?;
        let (frozen, draw) = self.check_beacon(&block, beacon)?;
        let block = self.install(block, message, next_keys.map(<[PublicKey]>::to_vec))?;
        self.frozen = frozen;
        if let Some(draw) = draw {
            self.draw = Some(draw);
        }
        Ok(block)
    }

    fn check_beacon(
        &self,
        block: &VerifiedSumeragiBlock,
        evidence: Option<&[u8]>,
    ) -> Result<(Option<Arc<FrozenV1>>, Option<OutcomeV1>), FinalityReadError> {
        let auth = &block.commitment().schedule.current.authorization;
        if auth.beacon == BeaconEpochBindingV1::PqV1 {
            match auth.last_height.checked_sub(block.height()) {
                Some(2) => {
                    need(self.frozen.is_none(), "unresolved prior PQ freeze")?;
                    let bytes = evidence
                        .ok_or_else(|| FinalityError("missing PQ freeze evidence".into()))?;
                    let round = RoundV1::from_parent(block).map_err(malformed)?;
                    let frozen = round.freeze(block, bytes).map_err(malformed)?;
                    return Ok((Some(Arc::new(frozen)), None));
                }
                Some(1) => {
                    let frozen = self
                        .frozen
                        .as_deref()
                        .ok_or_else(|| FinalityError("missing PQ parent".into()))?;
                    let bytes = evidence
                        .ok_or_else(|| FinalityError("missing PQ opening evidence".into()))?;
                    return Ok((
                        None,
                        Some(frozen.verify_pulse(block, bytes).map_err(malformed)?),
                    ));
                }
                _ => {}
            }
        }
        need(
            evidence.is_none() && self.frozen.is_none(),
            "unexpected PQ beacon evidence",
        )?;
        Ok((None, None))
    }

    /// Return the next height only if its authenticated configuration requires
    /// a public freeze or opening. A missing file may delay a local publisher,
    /// but it cannot turn either obligation into an ordinary execution vote.
    #[must_use]
    pub fn required_beacon_height(&self) -> Option<u64> {
        let (height, tip) = self.native.decisions.last_key_value()?;
        let next = height.checked_add(1)?;
        let super::ScheduledSlot::Ready(scheduled) = &tip.schedule.next else {
            return None;
        };
        let auth = &scheduled.epoch.authorization;
        (scheduled.height == next
            && auth.beacon == BeaconEpochBindingV1::PqV1
            && matches!(auth.last_height.checked_sub(next), Some(1 | 2)))
        .then_some(next)
    }

    /// Certified table at exactly B−2. It is dropped once B−1 is checked.
    #[must_use]
    pub fn frozen_beacon(&self) -> Option<&FrozenV1> {
        self.frozen.as_deref()
    }

    /// Most recent independently reconstructed and quorum-certified draw.
    #[must_use]
    pub const fn last_beacon_draw(&self) -> Option<OutcomeV1> {
        self.draw
    }

    /// Reverify a witness of the latest quorum-authenticated execution. This does
    /// not assert that a peer has disclosed the network's newest height.
    ///
    /// # Errors
    /// An empty prefix, genesis, stale proof, invalid native witness, or changed
    /// executed bytes, header, result, committee or transition.
    pub fn verify_retained_tip(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let tip = self.tip.as_ref().ok_or_else(missing_genesis)?;
        need(
            proof.height() >= 2 && self.authenticated_height() == Some(proof.height()),
            "PQ finality requires the last quorum-authenticated successor",
        )?;
        let block = self.native.verify_retained_decision(proof)?;
        let digest = self.digest(&block, &tip.parent, &self.keys, tip.next_keys.as_deref())?;
        need(digest == tip.digest, "retained PQ decision differs")?;
        Ok(block)
    }

    /// Local progress, including height one during initialization.
    #[must_use]
    pub fn authenticated_height(&self) -> Option<u64> {
        self.native.authenticated_height()
    }

    /// Keys responsible for the retained height, or the original pins before genesis.
    /// On Taira these stay empty before H and first expose the H+1 keys at H.
    #[must_use]
    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }

    /// Digest of the last admitted decision, including the ordinary genesis seed.
    /// A Taira migration has no digest before H. At H this returns the activation
    /// seed only. The first supplemental execution quorum is required at H+1.
    #[must_use]
    pub fn tip_digest(&self) -> Option<&[u8; 48]> {
        self.tip
            .as_ref()
            .map(|tip| &tip.digest)
            .or_else(|| self.migration.as_ref()?.seed.as_ref())
    }

    /// Independently pinned last BLS height, present only for the Taira migration.
    #[must_use]
    pub fn taira_activation_height(&self) -> Option<u64> {
        self.migration.as_ref().map(|cut| cut.activation_height)
    }

    /// Independently pinned native result of the Taira activation boundary.
    #[must_use]
    pub fn taira_activation_result(&self) -> Option<[u8; 32]> {
        self.migration.as_ref().map(|cut| cut.activation_result)
    }

    /// Original testnet execution pins in H+1 voting order, even after rotations.
    /// Their presence does not authenticate the cut or a subsequent execution.
    #[must_use]
    pub fn taira_initial_execution_keys(&self) -> Option<&[PublicKey]> {
        self.migration
            .as_ref()
            .map(|cut| cut.initial_keys.as_slice())
    }

    /// Require a retained Taira decision with both native and independent ML-DSA
    /// quorums after the verified historical handoff. Taira still uses BLS randomness.
    ///
    /// # Errors
    /// Rejects all other profiles and all native-only history including the cut.
    pub fn require_taira_mldsa_execution(&self) -> Result<(), FinalityError> {
        need(
            self.migration.as_ref().is_some_and(|cut| {
                cut.seed.is_some()
                    && self
                        .authenticated_height()
                        .is_some_and(|height| height > cut.activation_height)
                    && self
                        .tip
                        .as_ref()
                        .is_some_and(|tip| tip.voting == Algorithm::MlDsa)
            }),
            "Taira requires both ML-DSA quorums after the verified voting upgrade",
        )
    }

    /// True only for a native ML-DSA validator roster pinned from genesis.
    /// A later voting upgrade cannot relabel the trust root or its earlier decisions.
    /// Epoch selection can still depend on BLS. See [`Self::requires_bls_epoch_beacon`].
    #[must_use]
    pub fn native_is_mldsa(&self) -> bool {
        self.native.initial_epoch().committee.iter().all(|member| {
            member.validator.public_key().try_algorithm().ok() == Some(Algorithm::MlDsa)
        })
    }

    /// Whether this chain requires the current threshold BLS epoch selection beacon.
    /// The signed genesis fixes consensus mode across every successor. This check
    /// therefore applies even before the first selection pulse appears in a proof.
    #[must_use]
    pub const fn requires_bls_epoch_beacon(&self) -> bool {
        match self.native.initial_epoch().mode {
            ConsensusMode::Permissioned => false,
            ConsensusMode::Npos => !matches!(
                self.native.initial_epoch().authorization.beacon,
                BeaconEpochBindingV1::PqV1
            ),
        }
    }

    /// Require native ML-DSA votes and a schedule independent of the BLS beacon.
    /// Applications opt into this stricter policy separately from verifying the
    /// supplementary execution quorum.
    ///
    /// # Errors
    /// The native roster uses another signature suite or epoch selection requires BLS.
    pub fn require_native_mldsa_without_bls_beacon(&self) -> Result<(), FinalityError> {
        need(self.native_is_mldsa(), "native ML-DSA-65 finality required")?;
        need(
            !self.requires_bls_epoch_beacon(),
            "NPoS epoch selection requires the threshold BLS beacon",
        )
    }

    fn signing_keys(&self) -> &[PublicKey] {
        self.tip
            .as_ref()
            .and_then(|tip| tip.next_keys.as_deref())
            .unwrap_or(&self.keys)
    }

    fn verify_native_history(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let cut = self.migration.as_ref().ok_or_else(missing_genesis)?;
        let block = self.check_next(proof)?;
        if block.height() > 1 {
            block.verify_global_scope(self.network, self.native.chain_id())?;
        }
        if let Some(pins) = &cut.encoding
            && block.height() == pins.last_archived + 1
        {
            need(
                proof.block_header.hash() == pins.current_block
                    && block.result().0 == pins.current_result,
                "Taira current decision differs from encoding boundary",
            )?;
        }
        let schedule = &block.commitment().schedule;
        need(
            cut.seed.is_none()
                && block.height() <= cut.activation_height
                && schedule.current.mode == ConsensusMode::Npos
                && schedule.current.validator_algorithm().map_err(malformed)?
                    == Algorithm::BlsNormal,
            "Taira history must follow the original NPoS BLS voters through activation",
        )?;
        // Compute and check every fallible binding before publishing this native
        // decision. A bad cut must leave its predecessor available for retry.
        let seed = if block.height() == cut.activation_height {
            Some(self.activation_seed(&block, cut)?)
        } else {
            if let Some(boundary) = &schedule.boundary {
                need(
                    boundary.next.validator_algorithm().map_err(malformed)? == Algorithm::BlsNormal,
                    "native Taira voting changed before the pinned boundary",
                )?;
            }
            None
        };
        let verified = self.native.publish_successor::<FinalityReadError>(
            block.height(),
            |_| Ok(block.0),
            || Ok(()),
        )?;
        self.native.retain_recent_decisions(3);
        if let Some(seed) = seed {
            let cut = self.migration.as_mut().expect("checked Taira migration");
            self.keys.clone_from(&cut.initial_keys);
            cut.seed = Some(seed);
        }
        Ok(verified)
    }

    // The native reader already checked the exact incumbent-certified preparation,
    // transition ID, credentials, generation and beacon session. The pinned result
    // also commits that same activation and the ordered public keys it selects.
    fn activation_seed(
        &self,
        block: &VerifiedSumeragiBlock,
        cut: &TairaMigration,
    ) -> Result<[u8; 48], FinalityError> {
        let schedule = &block.commitment().schedule;
        let boundary = schedule.boundary.as_ref().ok_or_else(|| {
            FinalityError("Taira voting activation requires a native boundary".into())
        })?;
        let target = &boundary.next;
        need(
            block.result().0 == cut.activation_result
                && target.authorization.version == VOTING_UPGRADE_VERSION
                && target.authorization.decision == ValidatorEpochDecisionV1::Activate
                && Some(target.authorization.first_height) == cut.activation_height.checked_add(1)
                && target.validator_algorithm().map_err(malformed)? == Algorithm::MlDsa
                && target.committee.iter().all(|member| {
                    let key = member.validator.public_key();
                    key != &cut.authority && !cut.initial_keys.contains(key)
                }),
            "Taira activation differs from the pinned native result or ML-DSA assignment",
        )?;
        let mut digest = Sha3_384::new();
        digest.update(TAIRA_CUT_DOMAIN);
        digest.update(self.network.as_bytes());
        framed(&mut digest, self.native.chain_id().as_bytes())?;
        digest.update(self.native.instance().0);
        digest.update(self.genesis);
        digest.update(cut.activation_height.to_le_bytes());
        digest.update(block.core_hash().0);
        digest.update(cut.activation_result);
        digest.update(target.context_id().map_err(malformed)?);
        bind_epoch(&mut digest, target, &cut.initial_keys)?;
        Ok(digest.finalize().into())
    }

    fn check_next(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        need(
            self.authenticated_height().unwrap_or(0).checked_add(1) == Some(proof.height()),
            "PQ proof must immediately extend the authenticated prefix",
        )?;
        // Keep the checked graph private until every check, including PQ, succeeds.
        Ok(VerifiedSumeragiBlock(
            self.native.check(proof)?,
            self.native.root_scope(),
        ))
    }

    /// Determine whether the next native PQ boundary changes the ordered
    /// roster. This is a preflight for local assignment selection only. It
    /// neither advances the prefix nor authenticates an execution decision.
    ///
    /// # Errors
    /// Requires the exact next native decision at a signed PQ boundary
    /// following an independently verified pulse.
    pub fn pq_voters_changed(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<bool, FinalityReadError> {
        let block = self.check_next(proof)?;
        let schedule = &block.commitment().schedule;
        need(
            self.migration.is_none()
                && schedule.current.authorization.beacon == BeaconEpochBindingV1::PqV1
                && schedule.current.authorization.last_height == block.height()
                && self.last_beacon_draw().is_some(),
            "expected a verified PQ pulse and boundary",
        )?;
        let next = &schedule
            .boundary
            .as_ref()
            .ok_or_else(|| malformed("missing PQ boundary"))?
            .next;
        Ok(!next.committee.iter().map(|m| &m.validator).eq(schedule
            .current
            .committee
            .iter()
            .map(|m| &m.validator)))
    }

    fn prepare(
        &self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
    ) -> Result<(VerifiedSumeragiBlock, [u8; 48]), FinalityReadError> {
        if let Some(cut) = &self.migration {
            need(
                cut.seed.is_some() && proof.height() > cut.activation_height,
                "Taira execution votes begin immediately after the verified BLS activation",
            )?;
        }
        let parent = self.tip_digest().ok_or_else(missing_genesis)?;
        let block = self.check_next(proof)?;
        let digest = self.digest(&block, parent, self.signing_keys(), next_keys)?;
        Ok((block, digest))
    }

    fn install(
        &mut self,
        block: VerifiedSumeragiBlock,
        digest: [u8; 48],
        next_keys: Option<Vec<PublicKey>>,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let parent = self.tip_digest().copied().unwrap_or(self.genesis);
        let schedule = &block.commitment().schedule;
        let voting = schedule.current.validator_algorithm().map_err(malformed)?;
        let next_voting = schedule.boundary.as_ref().map_or(Ok(voting), |boundary| {
            boundary.next.validator_algorithm().map_err(malformed)
        })?;
        // The immutable check and this commit share the same exclusive caller.
        // Transfer its original graph through the native publication owner once.
        let verified = self.native.publish_successor::<FinalityReadError>(
            block.height(),
            |_| Ok(block.0),
            || Ok(()),
        )?;
        self.native.retain_recent_decisions(3);
        if let Some(keys) = self.tip.take().and_then(|tip| tip.next_keys) {
            self.keys = keys;
        }
        self.tip = Some(Tip {
            parent,
            digest,
            voting,
            next_voting,
            next_keys,
        });
        Ok(verified)
    }

    fn digest(
        &self,
        block: &VerifiedSumeragiBlock,
        parent: &[u8; 48],
        keys: &[PublicKey],
        next_keys: Option<&[PublicKey]>,
    ) -> Result<[u8; 48], FinalityError> {
        if block.height() > 1 {
            block.verify_global_scope(self.network, self.native.chain_id())?;
        }
        let certificate = block
            .block()
            .commit_certificate()
            .ok_or_else(|| FinalityError("missing native finality certificate".into()))?;
        let mut digest = Sha3_384::new();
        digest.update(DOMAIN);
        digest.update(self.network.as_bytes());
        framed(&mut digest, self.native.chain_id().as_bytes())?;
        digest.update(self.native.instance().0);
        digest.update(self.genesis);
        digest.update(parent);
        digest.update(block.height().to_le_bytes());
        digest.update(block.core_hash().0);
        digest.update(block.result().0);
        framed(&mut digest, certificate.consensus_header())?;
        framed(&mut digest, certificate.result_preimage())?;
        framed(&mut digest, &block.canonical_executed_wire()?)?;
        let schedule = &block.commitment().schedule;
        // Native verification already checked the exact incumbent-certified election,
        // preparation and activation. A retained boundary still belongs to its OLD seats.
        let expected = match &self.tip {
            None if self.migration.is_some() => Algorithm::MlDsa,
            None => self
                .native
                .initial_epoch()
                .validator_algorithm()
                .map_err(malformed)?,
            Some(tip) if self.authenticated_height() == Some(block.height()) => tip.voting,
            Some(tip) => tip.next_voting,
        };
        need(
            schedule.current.validator_algorithm().map_err(malformed)? == expected,
            "native voting algorithm differs from the certified schedule",
        )?;
        if let Some(cut) = &self.migration {
            need(
                cut.seed.is_some()
                    && block.height() > cut.activation_height
                    && expected == Algorithm::MlDsa
                    && !keys.contains(&cut.authority)
                    && next_keys.is_none_or(|next| !next.contains(&cut.authority)),
                "Taira execution needs post-activation ML-DSA voting and independent keys",
            )?;
        }
        for epoch in
            std::iter::once(&schedule.current).chain(schedule.boundary.iter().map(|b| &b.next))
        {
            need(
                epoch.committee.iter().all(|m| {
                    let key = m.validator.public_key();
                    !keys.contains(key)
                        && next_keys.is_none_or(|next| !next.contains(key))
                        && self.migration.as_ref().is_none_or(|cut| {
                            key != &cut.authority
                                && !cut.initial_keys.contains(key)
                                && key.try_algorithm().ok() == Some(Algorithm::MlDsa)
                        })
                }),
                "a native validator key was reused for execution finality",
            )?;
        }
        bind_rosters(
            &mut digest,
            &schedule.current,
            keys,
            schedule.boundary.as_ref().map(|boundary| &boundary.next),
            next_keys,
        )?;
        Ok(digest.finalize().into())
    }
}

fn missing_genesis() -> FinalityError {
    FinalityError("PQ finality requires the original genesis proof first".into())
}

fn framed(digest: &mut Sha3_384, bytes: &[u8]) -> Result<(), FinalityError> {
    digest.update(u64::try_from(bytes.len()).map_err(malformed)?.to_le_bytes());
    digest.update(bytes);
    Ok(())
}

fn validate_keys(keys: &[PublicKey], size: usize) -> Result<(), FinalityError> {
    need(
        is_valid_committee_size(size) && keys.len() == size,
        "expected one PQ key for each native Global slot",
    )?;
    for (index, key) in keys.iter().enumerate() {
        let (algorithm, bytes) = key.try_to_bytes().map_err(malformed)?;
        need(
            algorithm == Algorithm::MlDsa
                && bytes.len() == iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES
                && bytes.iter().any(|&byte| byte != 0)
                && !keys[..index].contains(key),
            "expected unique ML-DSA-65 validator keys",
        )?;
    }
    Ok(())
}

fn bind_rosters(
    digest: &mut Sha3_384,
    current: &ValidatorEpochContextV1,
    keys: &[PublicKey],
    successor: Option<&ValidatorEpochContextV1>,
    next_keys: Option<&[PublicKey]>,
) -> Result<(), FinalityError> {
    bind_epoch(digest, current, keys)?;
    digest.update([u8::from(successor.is_some())]);
    match (successor, next_keys) {
        (None, None) => Ok(()),
        (Some(epoch), Some(keys)) => bind_epoch(digest, epoch, keys),
        _ => Err(FinalityError(
            "PQ keys must transition exactly at native epoch boundaries".into(),
        )),
    }
}

fn bind_epoch(
    digest: &mut Sha3_384,
    epoch: &ValidatorEpochContextV1,
    keys: &[PublicKey],
) -> Result<(), FinalityError> {
    validate_keys(keys, epoch.committee.len())?;
    digest.update(epoch.authorization.epoch.to_le_bytes());
    digest.update(epoch.authorization.first_height.to_le_bytes());
    digest.update(epoch.authorization.last_height.to_le_bytes());
    digest.update(u64::try_from(keys.len()).map_err(malformed)?.to_le_bytes());
    for (member, key) in epoch.committee.iter().zip(keys) {
        framed(
            digest,
            member
                .validator
                .public_key()
                .try_to_bytes()
                .map_err(malformed)?
                .1,
        )?;
        framed(digest, &member.proof_of_possession)?;
        framed(digest, key.try_to_bytes().map_err(malformed)?.1)?;
    }
    Ok(())
}

fn verify_votes(
    keys: &[PublicKey],
    message: &[u8; 48],
    votes: &[(u8, Signature)],
) -> Result<(), FinalityError> {
    need(
        votes.len() == quorum(keys.len())
            && votes.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && votes.iter().all(|(slot, signature)| {
                usize::from(*slot) < keys.len()
                    && signature.payload().len() == iroha_crypto::ML_DSA_65_SIGNATURE_BYTES
            }),
        "expected an exact ordered ML-DSA-65 quorum of distinct validator slots",
    )?;
    for (slot, signature) in votes {
        need(
            signature.verify(&keys[usize::from(*slot)], message).is_ok(),
            "invalid ML-DSA-65 Global finality vote",
        )?;
    }
    Ok(())
}

#[cfg(all(test, feature = "pqc"))]
#[path = "pq_tests.rs"]
mod tests;
