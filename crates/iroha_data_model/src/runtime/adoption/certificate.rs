//! The certificate a network presents when it adopts the foundation at a checkpoint (§13).
//!
//! The last predecessor block H stays in a format this release does not decode. The
//! certificate carries what the first foundation block needs to know about the chain up to H,
//! and [`AdoptionCertificateV1::verify`] derives everything it can from original signatures:
//!
//! - the ledger headers of heights 1..=H, from the network identity to the record's block hash;
//! - the Core headers that end at H, the proposal bytes of H, its result and its `CommitQC`,
//!   under the committee that the certified result itself names;
//! - one statement about the exact [`AdoptionRecordV1`] from every validator of that committee.
//!
//! Three things rest on those statements and on the operator's pin alone: the imported State
//! root and selection, the digests of the import evidence and of the approval, and the
//! [genesis facts](AdoptedGenesisV1) that no carried header repeats. The file never authorizes
//! itself: `verify` takes the network and the record's identity from the caller's configuration.
//!
//! A chain above [`MAX_ADOPTION_LEDGER_HEADERS`] is refused. Nothing here shortens a history.

use iroha_crypto::{Hash, HashOf, PublicKey, SignatureOf};
use iroha_model_base::chain::ChainId;
use iroha_sumeragi::{
    crypto::{CertError, Crypto, Verifier},
    message::{BlockHeader as CoreHeader, Qc, VoteKind},
    preimage::payload_hash,
    types::{EpochId, Hash32},
};
use norito::codec::{Decode, Encode};

use super::{
    AdoptionAttestationError, SignedAdoptionAttestationV1, verify_all_adoption_attestations,
};
use crate::{
    NetworkId,
    block::{
        BlockHeader, MAX_PROPOSAL_PREFIX_BYTES, ParsedProposalPrefix,
        consensus::{SumeragiRootScope, ValidationError},
        parse_proposal_prefix,
    },
    runtime::lifecycle::{AdoptionRecordV1, LifecycleSignatureError, committee_digest},
    sumeragi_finality::{
        CertifiedResultError, CertifiedResultScope, CertifiedResultV1, ProofCrypto, core_epoch,
        pq::TAIRA_NETWORK_ID_V1, result_of_preimage,
    },
};

/// Digest purpose of [`AdoptionBoundaryFactsV1`].
pub const ADOPTION_BOUNDARY_DOMAIN: &[u8] = b"iroha:runtime:adoption-boundary:v1\0";
/// Digest purpose of [`AdoptionAuthorizationV1`].
pub const ADOPTION_AUTHORIZATION_DOMAIN: &[u8] = b"iroha:runtime:adoption-authorization:v1\0";
/// Longest predecessor chain a certificate describes. A longer one is refused, never truncated.
pub const MAX_ADOPTION_LEDGER_HEADERS: u64 = 65_536;
/// Most Core headers a certificate carries. A restart at H reads two more than the chain's
/// demotion window, which is 128 by default.
pub const MAX_ADOPTION_CORE_HEADERS: usize = 4_096;
/// Largest canonical certificate. It leaves room for one block of the maximum size.
pub const MAX_ADOPTION_CERTIFICATE_BYTES: usize = 64 * 1024 * 1024;

/// What the first foundation block needs to know about the predecessor chain.
#[derive(
    Clone, Debug, PartialEq, Eq, Encode, Decode, iroha_schema::IntoSchema, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::runtime::adoption::AdoptionBoundaryFactsV1")]
pub struct AdoptionBoundaryFactsV1 {
    /// Chain label that the consensus instance is derived from.
    pub chain_id: ChainId,
    /// Root scope that the signed genesis selected.
    pub root_scope: SumeragiRootScope,
    /// Ledger headers of heights 1..=H, in order.
    pub ledger_headers: Vec<BlockHeader>,
    /// Hash of each original journal body, in exact ledger order. The predecessor
    /// verifies each body before the committee signs this inventory.
    pub wire_hashes: Vec<Hash>,
    /// Consecutive Core headers that end at H. Height 1 has none.
    pub core_headers: Vec<CoreHeader>,
    /// Canonical proposal wire of H. It is hashed, and only its bounded prefix is read.
    pub proposal: Vec<u8>,
    /// Exact bytes `X ‖ body` whose digest is the certified result of H.
    pub result_preimage: Vec<u8>,
    /// Commit certificate of H, with its original signers and signature.
    pub commit_qc: Qc,
    /// Facts about block 1.
    pub genesis: AdoptedGenesisV1,
}

impl AdoptionBoundaryFactsV1 {
    /// `H(ADOPTION_BOUNDARY_DOMAIN ‖ canonical bytes)`.
    ///
    /// # Errors
    /// The facts cannot be encoded.
    pub fn digest(&self) -> Result<[u8; 32], AdoptionCertificateError> {
        let bytes = norito::encode_canonical(self)?;
        Ok(Hash::new_from_chunks(&[ADOPTION_BOUNDARY_DOMAIN, &bytes]).into())
    }
}

/// Facts about the predecessor's genesis, whose block this release cannot decode.
///
/// `verify` checks the signature over the genesis header. It checks `result` only if the Core
/// headers reach height 2, and `epoch` only against carried Core headers of the same epoch
/// number. The statements of all validators vouch for the rest.
#[derive(
    Clone, Debug, PartialEq, Eq, Encode, Decode, iroha_schema::IntoSchema, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::runtime::adoption::AdoptedGenesisV1")]
pub struct AdoptedGenesisV1 {
    /// Key that signed the genesis block.
    pub authority: PublicKey,
    /// Its original signature over the genesis header hash.
    pub signature: SignatureOf<BlockHeader>,
    /// Certified result of block 1. The Core hash of block 1 is its ledger hash.
    pub result: [u8; 32],
    /// Scheduling epoch that genesis installed.
    pub epoch: EpochId,
    /// Fingerprint of the consensus configuration in the signed genesis.
    pub config_fingerprint: Hash,
    /// Consensus settings authenticated at the predecessor's genesis.
    pub handshake: crate::parameter::system::ConsensusHandshakeMetadata,
    /// The original root fee policy with its identities mapped by the approved import.
    /// Later committed fee changes cannot redefine this handshake input.
    pub fee_policy: crate::block::consensus::RootFeePolicy,
    /// Initial ordinary signing policy, independently of genesis authority.
    pub signing_policy: crate::crypto_admission_policy::CryptoAdmissionPolicyV1,
}

/// Preimage of [`AdoptionRecordV1::authorization`]. No member may be zero.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    iroha_schema::IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::runtime::adoption::AdoptionAuthorizationV1")]
pub struct AdoptionAuthorizationV1 {
    /// [`AdoptionBoundaryFactsV1::digest`] of the carried facts.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub boundary: [u8; 32],
    /// Digest of the evidence that the State import produced.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub import_evidence: [u8; 32],
    /// Digest of the governance approval.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub approval: [u8; 32],
}

impl AdoptionAuthorizationV1 {
    /// `H(ADOPTION_AUTHORIZATION_DOMAIN ‖ canonical bytes)`, the record's authorization.
    ///
    /// # Errors
    /// A member is zero, or the value cannot be encoded.
    pub fn digest(&self) -> Result<[u8; 32], AdoptionCertificateError> {
        if [self.boundary, self.import_evidence, self.approval].contains(&[0; 32]) {
            return Err(AdoptionCertificateError::ZeroAuthorizationMember);
        }
        let bytes = norito::encode_canonical(self)?;
        Ok(Hash::new_from_chunks(&[ADOPTION_AUTHORIZATION_DOMAIN, &bytes]).into())
    }
}

/// An adoption record with everything that supports it. Decoding it establishes nothing;
/// [`Self::verify`] is the only way to a [`VerifiedAdoption`].
#[derive(
    Clone, Debug, PartialEq, Eq, Encode, Decode, iroha_schema::IntoSchema, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::runtime::adoption::AdoptionCertificateV1")]
pub struct AdoptionCertificateV1 {
    /// The trust anchor that the operator pins by [`AdoptionRecordV1::id`].
    pub record: AdoptionRecordV1,
    /// Preimage of the record's authorization.
    pub authorization: AdoptionAuthorizationV1,
    /// Facts that the authorization binds.
    pub facts: AdoptionBoundaryFactsV1,
    /// One statement about the record from every validator of the committee at H.
    pub statements: Vec<SignedAdoptionAttestationV1>,
}

/// The first check that an adoption certificate fails.
#[derive(Debug, thiserror::Error)]
pub enum AdoptionCertificateError {
    /// The canonical certificate is larger than [`MAX_ADOPTION_CERTIFICATE_BYTES`].
    #[error("adoption certificate has {0} bytes, above the limit")]
    Size(usize),
    /// The bytes are not one canonical certificate, or a local limit refused them.
    #[error("adoption certificate decoding: {0}")]
    Decode(#[source] norito::core::DecodeAttemptError),
    /// A value cannot be encoded.
    #[error(transparent)]
    Encoding(#[from] norito::Error),
    /// The record or committee identity cannot be derived.
    #[error(transparent)]
    Identity(#[from] LifecycleSignatureError),
    /// The record is not the one the operator pinned.
    #[error("adoption record differs from the pinned record")]
    Pin,
    /// The record names another network.
    #[error("adoption record names another network")]
    Network,
    /// Taira adopted through its own archive and has no certificate.
    #[error("Taira does not adopt through a certificate")]
    Taira,
    /// Block 1 has no Core header or commit certificate, so H is at least 2.
    #[error("adoption height {0} is below 2")]
    Height(u64),
    /// The chain is longer than [`MAX_ADOPTION_LEDGER_HEADERS`].
    #[error("adoption height {0} is above the supported chain length")]
    ChainTooLong(u64),
    /// A member of the authorization preimage is zero.
    #[error("adoption authorization has a zero member")]
    ZeroAuthorizationMember,
    /// The record's authorization is not the digest of the carried preimage.
    #[error("adoption record names another authorization")]
    Authorization,
    /// The authorization binds other boundary facts.
    #[error("adoption authorization names other boundary facts")]
    Boundary,
    /// The archive must bind the exact bytes of every historical block.
    #[error("adoption requires one wire digest per predecessor header")]
    WireInventory,
    /// The approved immutable genesis context is internally inconsistent.
    #[error("invalid adoption genesis handshake")]
    GenesisHandshake,
    /// The genesis fees must be legal for the independently verified root scope.
    #[error("invalid adoption genesis fee policy for the root scope")]
    GenesisFeePolicy,
    /// There is not exactly one ledger header for every height up to H.
    #[error("adoption needs one ledger header per height, found {0}")]
    LedgerHeaderCount(usize),
    /// The ledger header in the place of this height has another height.
    #[error("ledger header of height {0} is out of place")]
    LedgerHeaderHeight(u64),
    /// This block has a data-availability bundle, which a foundation node cannot load.
    #[error("block {0} commits a data-availability bundle")]
    DataAvailability(u64),
    /// The ledger header of this height does not name its predecessor.
    #[error("ledger header of height {0} does not extend its predecessor")]
    LedgerHeaderLink(u64),
    /// The first ledger header is not the network's genesis.
    #[error("first ledger header is not the genesis of the network")]
    GenesisHash,
    /// The last ledger header is not the record's block.
    #[error("last ledger header is not the recorded block")]
    CheckpointHash,
    /// The genesis signature does not verify under the named authority.
    #[error("genesis signature: {0}")]
    GenesisSignature(#[source] iroha_crypto::Error),
    /// The result preimage is not a canonical certified result of the root scope.
    #[error("result of the adoption block: {0}")]
    Result(#[source] CertifiedResultError),
    /// The result belongs to another height or block time.
    #[error("result names another block")]
    ResultBlock,
    /// The result belongs to another network.
    #[error("result names another network")]
    ResultNetwork,
    /// The certified World root is not the record's predecessor root.
    #[error("result certifies another World root")]
    WorldRoot,
    /// The committee in the certified schedule is not the record's committee.
    #[error("result names another committee")]
    Committee,
    /// The certified schedule yields no usable epoch or committee keys.
    #[error("schedule of the adoption block: {0}")]
    Schedule(String),
    /// The root scope is invalid, so it has no consensus instance.
    #[error("adoption root scope: {0}")]
    RootScope(#[source] ValidationError),
    /// There is no Core header, more than [`MAX_ADOPTION_CORE_HEADERS`], or one below height 2.
    #[error("adoption cannot use {0} Core headers")]
    CoreHeaderCount(usize),
    /// The Core headers are not consecutive heights that end at H.
    #[error("Core header of height {0} is out of place")]
    CoreHeaderHeight(u64),
    /// The Core header of this height belongs to another consensus instance.
    #[error("Core header of height {0} names another instance")]
    CoreHeaderInstance(u64),
    /// The Core header of this height contradicts the genesis epoch.
    #[error("Core header of height {0} contradicts the genesis epoch")]
    GenesisEpoch(u64),
    /// The Core header of height 2 names another genesis block.
    #[error("Core header of height 2 names another genesis block")]
    GenesisParent,
    /// The Core header of height 2 names another genesis result.
    #[error("Core header of height 2 names another genesis result")]
    GenesisResult,
    /// The Core header of this height does not name its predecessor.
    #[error("Core header of height {0} does not extend its predecessor")]
    CoreHeaderLink(u64),
    /// The last Core header is not in the epoch of the certified schedule.
    #[error("Core header of the adoption block names another epoch")]
    CheckpointEpoch,
    /// The proposal has another length than the last Core header states.
    #[error("proposal length differs from the Core header")]
    ProposalLength,
    /// The proposal has another hash than the last Core header states.
    #[error("proposal hash differs from the Core header")]
    ProposalHash,
    /// The proposal is not a canonical block wire.
    #[error("proposal of the adoption block: {0}")]
    ProposalPrefix(#[source] norito::core::DecodeAttemptError),
    /// The proposal does not hold the last ledger header. A block that merges lane blocks also
    /// fails here, because its executed header differs from its proposal.
    #[error("proposal holds another ledger header")]
    ProposalHeader,
    /// The certificate is not a `CommitQC` for the last Core header and the carried result.
    #[error("commit certificate names another decision")]
    CommitSubject,
    /// The commit certificate does not verify under the certified committee.
    #[error("commit certificate: {0:?}")]
    CommitQc(CertError),
    /// The statements do not cover the committee exactly.
    #[error(transparent)]
    Statements(#[from] AdoptionAttestationError),
}

fn check_size(bytes: usize) -> Result<(), AdoptionCertificateError> {
    if bytes > MAX_ADOPTION_CERTIFICATE_BYTES {
        return Err(AdoptionCertificateError::Size(bytes));
    }
    Ok(())
}

impl AdoptionCertificateV1 {
    /// Decode one canonical certificate. The byte limit applies before any allocation.
    ///
    /// # Errors
    /// The input is too large or not canonical, or a local decode limit refused it.
    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, AdoptionCertificateError> {
        check_size(bytes.len())?;
        norito::decode_canonical_for_admission(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(AdoptionCertificateError::Decode)
    }

    /// Encode the certificate, refusing one that [`Self::decode_canonical`] would refuse by size.
    ///
    /// # Errors
    /// The certificate is too large or cannot be encoded.
    pub fn encode_canonical(&self) -> Result<Vec<u8>, AdoptionCertificateError> {
        check_size(norito::canonical_frame_len(self)?)?;
        Ok(norito::encode_canonical(self)?)
    }

    /// Verify the certificate for `network` against the operator's `pin`.
    ///
    /// The checks run in the order of [`AdoptionCertificateError`]'s variants. The pin comes
    /// first, so every later check sees only values that the pinned record binds. The consensus
    /// instance is derived from the scope, network and chain label, never read from a header.
    ///
    /// The caller must still compare the Core window with the demotion window in its
    /// authenticated State ([`VerifiedAdoption::first_core_height`]), and must rebuild the
    /// imported State root. Neither can be decided from the certificate.
    ///
    /// # Errors
    /// The first failed check.
    pub fn verify(
        self,
        network: NetworkId,
        pin: &[u8; 32],
    ) -> Result<VerifiedAdoption, AdoptionCertificateError> {
        let Self {
            record,
            authorization,
            facts,
            statements,
        } = self;
        check_record(&record, network, pin)?;
        if authorization.digest()? != record.authorization {
            return Err(AdoptionCertificateError::Authorization);
        }
        if facts.digest()? != authorization.boundary {
            return Err(AdoptionCertificateError::Boundary);
        }
        let checkpoint = check_ledger_chain(&record, &facts.ledger_headers)?;
        if facts.wire_hashes.len() != facts.ledger_headers.len() {
            return Err(AdoptionCertificateError::WireInventory);
        }
        facts
            .root_scope
            .validate()
            .map_err(AdoptionCertificateError::RootScope)?;
        if facts.genesis.handshake.validate().is_err() {
            return Err(AdoptionCertificateError::GenesisHandshake);
        }
        facts
            .genesis
            .fee_policy
            .validate_for_scope(&facts.root_scope)
            .map_err(|_| AdoptionCertificateError::GenesisFeePolicy)?;
        let genesis_hash = network.into_genesis_hash();
        facts
            .genesis
            .signature
            .verify_hash(&facts.genesis.authority, genesis_hash)
            .map_err(AdoptionCertificateError::GenesisSignature)?;

        let certified_result = check_result(&record, &facts, &checkpoint)?;
        let schedule = &certified_result.commitment().schedule.current;
        let committee: Vec<PublicKey> = schedule
            .committee
            .iter()
            .map(|member| member.validator.public_key().clone())
            .collect();
        if committee_digest(&committee)? != record.committee {
            return Err(AdoptionCertificateError::Committee);
        }
        let epoch = core_epoch(schedule)
            .map_err(|error| AdoptionCertificateError::Schedule(error.to_string()))?
            .id;
        let (crypto, core_committee) =
            ProofCrypto::from_keys(schedule.committee.iter().map(|member| {
                (
                    member.validator.public_key(),
                    member.proof_of_possession.as_slice(),
                )
            }))
            .map_err(|error| AdoptionCertificateError::Schedule(error.to_string()))?;

        let instance = facts
            .root_scope
            .instance_id(&crypto, network, facts.chain_id.as_str())
            .map_err(AdoptionCertificateError::RootScope)?;
        let window = check_core_window(&record, &facts, &crypto, instance, genesis_hash)?;
        if window.checkpoint.epoch != epoch {
            return Err(AdoptionCertificateError::CheckpointEpoch);
        }
        check_proposal(&facts.proposal, window.checkpoint, &checkpoint, &crypto)?;

        let result = result_of_preimage(&facts.result_preimage)
            .ok_or(AdoptionCertificateError::CommitSubject)?;
        let qc = &facts.commit_qc;
        if qc.kind != VoteKind::Commit
            || qc.height != record.height
            || qc.block_hash != window.checkpoint_hash
            || qc.result != result
        {
            return Err(AdoptionCertificateError::CommitSubject);
        }
        // The quorum signs the Core header and the result, so it also vouches for the beacon
        // values in both. They are not checked again here.
        Verifier::new(&crypto, &instance, &epoch, &core_committee)
            .verify_qc(qc)
            .map_err(AdoptionCertificateError::CommitQc)?;
        verify_all_adoption_attestations(&record, &committee, &statements)?;

        let (first_core_height, core_hash) = (window.first_height, window.checkpoint_hash);
        if facts.genesis.handshake.sumeragi_context.root_scope != facts.root_scope {
            return Err(AdoptionCertificateError::GenesisHandshake);
        }
        Ok(VerifiedAdoption {
            commit_qc_bytes: norito::encode_canonical(&facts.commit_qc)?,
            record,
            record_id: *pin,
            authorization,
            facts,
            checkpoint,
            certified_result,
            committee,
            instance,
            core_hash,
            result,
            first_core_height,
        })
    }
}

fn check_record(
    record: &AdoptionRecordV1,
    network: NetworkId,
    pin: &[u8; 32],
) -> Result<(), AdoptionCertificateError> {
    if record.id()? != *pin {
        return Err(AdoptionCertificateError::Pin);
    }
    if record.network != network {
        return Err(AdoptionCertificateError::Network);
    }
    if *network.as_bytes() == TAIRA_NETWORK_ID_V1 {
        return Err(AdoptionCertificateError::Taira);
    }
    if record.height < 2 {
        return Err(AdoptionCertificateError::Height(record.height));
    }
    if record.height > MAX_ADOPTION_LEDGER_HEADERS {
        return Err(AdoptionCertificateError::ChainTooLong(record.height));
    }
    Ok(())
}

/// Check heights 1..=H from the network identity to the recorded block; return the last header.
fn check_ledger_chain(
    record: &AdoptionRecordV1,
    headers: &[BlockHeader],
) -> Result<BlockHeader, AdoptionCertificateError> {
    let count = || AdoptionCertificateError::LedgerHeaderCount(headers.len());
    if u64::try_from(headers.len()).ok() != Some(record.height) {
        return Err(count());
    }
    let mut previous: Option<HashOf<BlockHeader>> = None;
    for (height, header) in (1_u64..).zip(headers) {
        if header.height().get() != height {
            return Err(AdoptionCertificateError::LedgerHeaderHeight(height));
        }
        if header.da_commitments_hash().is_some() || header.da_pin_intents_hash().is_some() {
            return Err(AdoptionCertificateError::DataAvailability(height));
        }
        if header.prev_block_hash() != previous {
            return Err(AdoptionCertificateError::LedgerHeaderLink(height));
        }
        let hash = header.try_hash()?;
        if height == 1 && NetworkId::from_genesis_hash(hash) != record.network {
            return Err(AdoptionCertificateError::GenesisHash);
        }
        previous = Some(hash);
    }
    if previous.map(|hash| <[u8; 32]>::from(Hash::from(hash))) != Some(record.block_hash) {
        return Err(AdoptionCertificateError::CheckpointHash);
    }
    headers.last().copied().ok_or_else(count)
}

/// Decode the result of H and check it against the ledger header and the record.
///
/// The decoder accepts only the canonical bytes of the current layout, so a predecessor result
/// whose layout differs is refused rather than reinterpreted.
fn check_result(
    record: &AdoptionRecordV1,
    facts: &AdoptionBoundaryFactsV1,
    checkpoint: &BlockHeader,
) -> Result<CertifiedResultV1, AdoptionCertificateError> {
    let result = CertifiedResultV1::decode(
        &facts.result_preimage,
        CertifiedResultScope::from(facts.root_scope),
    )
    .map_err(AdoptionCertificateError::Result)?;
    result
        .check_block(record.height, checkpoint.creation_time_ms)
        .map_err(|_| AdoptionCertificateError::ResultBlock)?;
    // `decode` has checked that the header and the schedule name the same network.
    if result.header().network_id() != *record.network.as_bytes() {
        return Err(AdoptionCertificateError::ResultNetwork);
    }
    if *result.commitment().execution.world_state_root.payload() != record.predecessor_world_root {
        return Err(AdoptionCertificateError::WorldRoot);
    }
    Ok(result)
}

/// The Core header of H, its hash, and the height of the first Core header.
struct CoreWindow<'a> {
    checkpoint: &'a CoreHeader,
    checkpoint_hash: Hash32,
    first_height: u64,
}

fn check_core_window<'a>(
    record: &AdoptionRecordV1,
    facts: &'a AdoptionBoundaryFactsV1,
    crypto: &dyn Crypto,
    instance: Hash32,
    genesis_hash: HashOf<BlockHeader>,
) -> Result<CoreWindow<'a>, AdoptionCertificateError> {
    let headers = &facts.core_headers;
    let count = || AdoptionCertificateError::CoreHeaderCount(headers.len());
    if headers.is_empty() || headers.len() > MAX_ADOPTION_CORE_HEADERS {
        return Err(count());
    }
    let first_height = u64::try_from(headers.len())
        .ok()
        .and_then(|carried| record.height.checked_sub(carried))
        .and_then(|before| before.checked_add(1))
        .filter(|first| *first >= 2)
        .ok_or_else(count)?;
    let genesis = &facts.genesis;
    let mut last: Option<(&CoreHeader, Hash32)> = None;
    for (height, header) in (first_height..).zip(headers) {
        if header.height != height {
            return Err(AdoptionCertificateError::CoreHeaderHeight(height));
        }
        if header.instance != instance {
            return Err(AdoptionCertificateError::CoreHeaderInstance(height));
        }
        if header.epoch.epoch < genesis.epoch.epoch
            || (header.epoch.epoch == genesis.epoch.epoch && header.epoch != genesis.epoch)
        {
            return Err(AdoptionCertificateError::GenesisEpoch(height));
        }
        if height == 2 {
            if header.parent_hash.0 != <[u8; 32]>::from(Hash::from(genesis_hash)) {
                return Err(AdoptionCertificateError::GenesisParent);
            }
            if header.parent_result.0 != genesis.result {
                return Err(AdoptionCertificateError::GenesisResult);
            }
        }
        if last.is_some_and(|(_, hash)| hash != header.parent_hash) {
            return Err(AdoptionCertificateError::CoreHeaderLink(height));
        }
        last = Some((header, header.hash(crypto)));
    }
    let (checkpoint, checkpoint_hash) = last.ok_or_else(count)?;
    Ok(CoreWindow {
        checkpoint,
        checkpoint_hash,
        first_height,
    })
}

/// Tie the Core header of H to its ledger header.
///
/// No Core header field holds the ledger hash. The header commits the proposal bytes, and the
/// proposal starts with the block signatures and the ledger header. No transaction is decoded.
fn check_proposal(
    proposal: &[u8],
    core: &CoreHeader,
    ledger: &BlockHeader,
    crypto: &dyn Crypto,
) -> Result<(), AdoptionCertificateError> {
    if u32::try_from(proposal.len()).ok() != Some(core.payload_len) {
        return Err(AdoptionCertificateError::ProposalLength);
    }
    if payload_hash(crypto, proposal) != core.payload_hash {
        return Err(AdoptionCertificateError::ProposalHash);
    }
    let prefix = proposal
        .get(..MAX_PROPOSAL_PREFIX_BYTES)
        .unwrap_or(proposal);
    let parsed = parse_proposal_prefix(prefix, proposal.len())
        .map_err(AdoptionCertificateError::ProposalPrefix)?;
    if parsed.as_ref().map(ParsedProposalPrefix::header) != Some(ledger) {
        return Err(AdoptionCertificateError::ProposalHeader);
    }
    Ok(())
}

/// An adoption certificate that passed every check against one network and one pin.
///
/// It has no public constructor and no codec: only [`AdoptionCertificateV1::verify`] makes one.
/// It does not say that the local State has the recorded root, and it is not a permission to
/// vote above H.
#[derive(Clone, Debug)]
pub struct VerifiedAdoption {
    commit_qc_bytes: Vec<u8>,
    record: AdoptionRecordV1,
    record_id: [u8; 32],
    authorization: AdoptionAuthorizationV1,
    facts: AdoptionBoundaryFactsV1,
    checkpoint: BlockHeader,
    certified_result: CertifiedResultV1,
    committee: Vec<PublicKey>,
    instance: Hash32,
    core_hash: Hash32,
    result: Hash32,
    first_core_height: u64,
}

impl VerifiedAdoption {
    /// Canonical encoding of the verified decision, retained for first-successor service.
    #[must_use]
    pub fn commit_qc_bytes(&self) -> &[u8] {
        &self.commit_qc_bytes
    }
    /// The pinned record.
    #[must_use]
    pub const fn record(&self) -> &AdoptionRecordV1 {
        &self.record
    }
    /// Identity of the record, equal to the operator's pin.
    #[must_use]
    pub const fn record_id(&self) -> &[u8; 32] {
        &self.record_id
    }
    /// Preimage of the record's authorization.
    #[must_use]
    pub const fn authorization(&self) -> &AdoptionAuthorizationV1 {
        &self.authorization
    }
    /// The checked facts. See [`AdoptedGenesisV1`] for the ones only the statements support.
    #[must_use]
    pub const fn facts(&self) -> &AdoptionBoundaryFactsV1 {
        &self.facts
    }
    /// Ledger header of H.
    #[must_use]
    pub const fn checkpoint_header(&self) -> &BlockHeader {
        &self.checkpoint
    }
    /// Ledger header of a height from 1 to H.
    #[must_use]
    pub fn ledger_header(&self, height: u64) -> Option<&BlockHeader> {
        let index = usize::try_from(height.checked_sub(1)?).ok()?;
        self.facts.ledger_headers.get(index)
    }
    /// Certified result of H, with the schedule that the next heights start from.
    #[must_use]
    pub const fn certified_result(&self) -> &CertifiedResultV1 {
        &self.certified_result
    }
    /// Committee at H, in consensus order.
    #[must_use]
    pub fn committee(&self) -> &[PublicKey] {
        &self.committee
    }
    /// Consensus instance derived from the scope, network and chain label.
    #[must_use]
    pub const fn instance(&self) -> Hash32 {
        self.instance
    }
    /// Core hash of H, the parent hash of height H+1.
    #[must_use]
    pub const fn core_hash(&self) -> Hash32 {
        self.core_hash
    }
    /// Result digest of H, the parent result of height H+1.
    #[must_use]
    pub const fn result(&self) -> Hash32 {
        self.result
    }
    /// Height of the first carried Core header. A node whose committed demotion window reaches
    /// below it cannot start from this certificate.
    #[must_use]
    pub const fn first_core_height(&self) -> u64 {
        self.first_core_height
    }
}

/// Synthetic predecessor with genuine validator signatures for cross-crate tests.
#[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
pub mod test_fixtures;
