//! Native epoch roots derived from exact authenticated signed genesis.
//!
//! Genesis execution results do not supply signing authority. This reader uses only signed
//! registrations, metadata and `NPoS` parameters; the executed overlay must independently match
//! the same context before its result or retained schedule can be published.

use crate::{
    NetworkId,
    block::{BlockHeader, SignedBlock},
    isi::SetParameter,
    parameter::{
        CustomParameter, Parameter,
        system::{ConsensusMode, SumeragiNposParameters},
    },
    sumeragi::epoch::{
        BeaconEpochBindingV1, ValidatorCommitteeMemberV1, ValidatorEpochAuthorizationV1,
        ValidatorEpochContextV1,
    },
    transaction::{
        Executable, TransactionDomain,
        signed::{EncodeRefusal, TransactionSignatureError},
    },
};
use iroha_crypto::{Hash, HashOf, PublicKey};
use iroha_model_base::peer::PeerId;

mod xmss;
pub use xmss::{
    GenesisXmssRosterV1, XMSS_PARAMETER_ID_V1, decode_xmss_parameter_v1, xmss_parameter_v1,
};

const PQ_BEACON_PARAMETER_ID: &str = "sumeragi_pq_beacon";

/// Exact opt-in for the Global NPoS hash-commitment beacon. Include it once
/// among the original signed genesis instructions to select the V1 policy.
#[must_use]
pub fn pq_beacon_parameter_v1() -> CustomParameter {
    CustomParameter::new(
        PQ_BEACON_PARAMETER_ID
            .parse()
            .expect("fixed PQ beacon parameter id"),
        iroha_primitives::json::Json::new("v1"),
    )
}

/// An invalid signed genesis or its original, unfinished JSON decoding attempt.
///
/// This local read error is not a signed rejection and has no wire codec. Callers must
/// classify the original decoder cause before publishing a deterministic verdict.
#[derive(Debug, Clone, thiserror::Error)]
pub enum GenesisReadError {
    /// Signed authority, commitments, metadata, or policy bounds are invalid.
    #[error("{0}")]
    Invalid(String),
    /// The original signed parameter decoder did not complete successfully.
    #[error("signed genesis JSON: {0}")]
    Json(#[from] norito::json::Error),
    /// This build lacks the implementation that a registered key, signer key
    /// or original signature needs. Not a verdict on the genesis: a node with the
    /// implementation authenticates the same bytes, so a caller defers
    /// (`ExecutionDeferral::CryptoImplementationUnavailable`) and never reports
    /// the genesis invalid or foreign.
    #[error("{0}")]
    CryptoImplementationUnavailable(iroha_crypto::UnsupportedImplementation),
    /// This node could not encode a signed genesis message: the signed message
    /// of an original transaction signature, or the signed genesis block that
    /// the pinned reader encodes again to compare with the pinned bytes,
    /// including checkpoint wire and configuration fingerprint work. A
    /// local allocation failed, or the caller's encode-work allowance ran out
    /// ([`EncodeRefusal::is_local`]). Not a verdict on the genesis: a node with
    /// the memory or the allowance authenticates the same bytes, so a caller
    /// defers (`ExecutionDeferral::AllocationUnavailable` or
    /// `ActiveMemoryCapacity`) and never reports the genesis invalid or foreign.
    /// A message with no canonical encoding, which every node finds, stays
    /// invalid.
    #[error("this node could not encode a signed genesis message: {0}")]
    MessageUnencoded(EncodeRefusal),
}

impl GenesisReadError {
    /// Whether this is a refusal of this node and not of the genesis: a missing
    /// implementation or a signed message this node could not encode. A caller
    /// defers on it.
    #[must_use]
    pub const fn is_local(&self) -> bool {
        match self {
            Self::CryptoImplementationUnavailable(_) => true,
            Self::MessageUnencoded(refusal) => refusal.is_local(),
            Self::Invalid(_) | Self::Json(_) => false,
        }
    }

    /// Preserve an unfinished canonical encoding before its work scope ends.
    pub(super) fn from_encoding(error: norito::Error) -> Self {
        let refusal = EncodeRefusal::classify(&error);
        if refusal.is_local() {
            Self::MessageUnencoded(refusal)
        } else {
            Self::Invalid(error.to_string())
        }
    }

    /// Keep a missing local implementation apart from a refused signature or key.
    fn from_crypto(error: iroha_crypto::Error) -> Self {
        match error {
            iroha_crypto::Error::UnsupportedImplementation(original) => {
                Self::CryptoImplementationUnavailable(original)
            }
            refused => Self::Invalid(refused.to_string()),
        }
    }

    /// As [`Self::from_crypto`], for a transaction signature, which also keeps a
    /// signed message this node could not encode apart from a refused signature.
    fn from_transaction_signature(error: TransactionSignatureError) -> Self {
        match error {
            TransactionSignatureError::UnsupportedImplementation(original) => {
                Self::CryptoImplementationUnavailable(original)
            }
            TransactionSignatureError::MessageUnencoded(refusal) if refusal.is_local() => {
                Self::MessageUnencoded(refusal)
            }
            refused => Self::Invalid(refused.to_string()),
        }
    }
}

impl From<String> for GenesisReadError {
    fn from(error: String) -> Self {
        Self::Invalid(error)
    }
}
impl From<&str> for GenesisReadError {
    fn from(error: &str) -> Self {
        Self::Invalid(error.into())
    }
}

/// Complete projections of the one authenticated signed-genesis reconstruction.
///
/// This local move-only result has no wire codec and proves no result-only execution finality.
/// Consumers still bind their independently selected network, chain label and original source.
#[derive(Debug)]
pub struct AuthenticatedGenesis {
    xmss: Option<GenesisXmssRosterV1>,
    /// Complete native epoch reconstructed from the original signed instructions.
    epoch: ValidatorEpochContextV1,
    /// Exact already decoded metadata scalars, also needed by independently pinned owners.
    metadata: crate::parameter::system::ConsensusHandshakeMetadata,
}

impl AuthenticatedGenesis {
    /// Return the auxiliary signing roster only after signed genesis validation.
    #[must_use]
    pub fn xmss_roster(&self) -> Option<&GenesisXmssRosterV1> {
        self.xmss.as_ref()
    }

    /// Exact genesis-header network identity authenticated from the original signed source.
    #[must_use]
    pub const fn network_id(&self) -> NetworkId {
        self.epoch.network_id
    }

    /// Copy the exact metadata produced by this original canonical authentication.
    /// This performs no decoding and grants no execution-result or mutable-state authority.
    #[must_use]
    pub const fn metadata(&self) -> crate::parameter::system::ConsensusHandshakeMetadata {
        self.metadata
    }

    /// Move the exact complete epoch and copied root scope from their sole signed-body producer.
    /// This neither clones their graph nor confers result-only execution or source authority.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        ValidatorEpochContextV1,
        crate::block::consensus::SumeragiRootScope,
    ) {
        (self.epoch, self.metadata.sumeragi_context.root_scope)
    }
}

/// Authenticate the genesis body and reconstruct its complete native signing context.
/// The returned epoch and scope are independent of result-only certificate data and mutable World.
/// Its network identity is the signed genesis header hash, not a caller-selected network.
///
/// # Errors
/// Rejects non-genesis input, invalid proposal commitments or original signatures,
/// ambiguous authority or consensus metadata, malformed signed parameters, and an
/// invalid reconstructed epoch or committee.
pub fn authenticated_genesis(
    genesis: &SignedBlock,
) -> Result<AuthenticatedGenesis, GenesisReadError> {
    authenticated_genesis_with_validation(genesis, None)
}

// Source authentication and signed reconstruction always precede pure context reuse.
// Standalone readers retain their original independent validation-only path.
pub(super) fn authenticated_genesis_with_validation(
    genesis: &SignedBlock,
    validation: Option<&super::EpochValidationScope>,
) -> Result<AuthenticatedGenesis, GenesisReadError> {
    authenticate_with_policy(genesis, validation, &mut OrdinaryPolicy(None))
}

// The ordinary and retained owners run exactly the same signature, instruction,
// metadata and complete epoch checks, in the same order.
fn authenticate_with_policy<P: PolicySource>(
    genesis: &SignedBlock,
    validation: Option<&super::EpochValidationScope>,
    policy: &mut P,
) -> Result<AuthenticatedGenesis, P::Error> {
    if !genesis.header().is_genesis() {
        return Err("native epoch root requires height-one signed genesis".into());
    }
    genesis.validate_proposal_commitments()?;
    let first = genesis
        .external_transactions()
        .next()
        .ok_or("signed genesis is empty")?;
    // Genesis transactions carry their witness like any other
    // (`specs/account_id_commitment.md` section 6.10): the signer is the first
    // transaction's bound single key, and a multisig witness has none.
    let signer = &first
        .bound_authority_witness()
        .map_err(|_| "genesis requires one exact signing authority")?
        .view()
        .single_public_key()
        .map_err(|error| -> P::Error {
            match error {
                crate::account::WitnessKeyError::UnsupportedImplementation(original) => {
                    GenesisReadError::CryptoImplementationUnavailable(original).into()
                }
                _ => "genesis requires one exact signing authority".into(),
            }
        })?;
    let mut signatures = genesis.signatures();
    let signature = signatures
        .next()
        .ok_or("signed genesis has no block signature")?;
    if signature.index() != 0 || signatures.next().is_some() {
        return Err("genesis must carry exactly its index-zero authority signature".into());
    }
    signature
        .signature()
        .verify_hash(signer, genesis.hash())
        .map_err(|error| P::Error::from(GenesisReadError::from_crypto(error)))?;
    let mut npos_seen = false;
    let mut pq_beacon = false;
    let mut xmss = None;
    for (transaction_index, transaction) in genesis.external_transactions().enumerate() {
        if transaction.authority().bind_signer_key(signer).is_err()
            || transaction.domain() != &TransactionDomain::Genesis
        {
            return Err("genesis transaction changes its signing authority or domain".into());
        }
        transaction
            .verify_signature()
            .map_err(|error| P::Error::from(GenesisReadError::from_transaction_signature(error)))?;
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Err("genesis epoch authority requires explicit signed instructions".into());
        };
        for (instruction_index, instruction) in instructions.iter().enumerate() {
            let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(custom) = set.inner() else {
                continue;
            };
            if custom.id().name().as_ref() == XMSS_PARAMETER_ID_V1 {
                if xmss.is_some() {
                    return Err("duplicate signed XMSS registration".into());
                }
                xmss = Some(decode_xmss_parameter_v1(custom).map_err(P::Error::from)?);
                continue;
            }
            if custom.id().name().as_ref() == PQ_BEACON_PARAMETER_ID {
                // Compare the exact canonical JSON text without reparsing
                // a potentially unbounded or ambiguous policy object.
                if pq_beacon || custom.payload().get() != r#""v1""# {
                    return Err("duplicate or invalid signed PQ beacon policy".into());
                }
                pq_beacon = true;
                continue;
            }
            if custom.id() != &SumeragiNposParameters::parameter_id() {
                continue;
            }
            policy.read(custom, (transaction_index, instruction_index))?;
            if npos_seen {
                return Err("genesis repeats its signed NPoS parameter authority".into());
            }
            npos_seen = true;
        }
    }
    let metadata = signed_genesis_consensus_metadata(genesis)?;
    if metadata.wire_protocol_version != u32::from(crate::sumeragi::PROTOCOL_VERSION) {
        return Err("genesis metadata does not bind the current native protocol".into());
    }
    let mode = ConsensusMode::from(metadata.mode);
    if pq_beacon
        && (mode != ConsensusMode::Npos
            || metadata.sumeragi_context.root_scope
                != crate::block::consensus::SumeragiRootScope::Global
            || signer.try_algorithm() != Ok(iroha_crypto::Algorithm::MlDsa))
    {
        return Err("PQ beacon requires ML-DSA signed Global NPoS genesis".into());
    }
    let network_id = NetworkId::from_genesis_hash(genesis.hash());
    let (last_height, leader_seed) = match mode {
        ConsensusMode::Permissioned => (
            u64::MAX,
            Hash::new_from_chunks(&[
                b"iroha:native-permissioned-leader:v1",
                &[0],
                network_id.as_bytes(),
            ])
            .into(),
        ),
        ConsensusMode::Npos => {
            let parameters = policy
                .parameters()
                .ok_or("NPoS genesis omits its signed epoch length and seed")?;
            crate::nexus::ValidatorElectionPolicyV1::validate_npos_parameters(parameters)?;
            (parameters.epoch_length_blocks.get(), parameters.epoch_seed)
        }
    };
    let committee: Vec<ValidatorCommitteeMemberV1> = super::genesis_registrations(genesis)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(
            |(validator, proof_of_possession)| ValidatorCommitteeMemberV1 {
                validator,
                proof_of_possession,
            },
        )
        .collect();
    // Generation zero is the signed registered roster itself; no separate key template exists.
    let mut authorization =
        ValidatorEpochAuthorizationV1::genesis_from_committee(network_id, &committee, last_height)
            .map_err(|error| error.to_string())?;
    if pq_beacon {
        authorization.beacon = BeaconEpochBindingV1::PqV1;
    }
    let epoch = ValidatorEpochContextV1 {
        da_layout: metadata.sumeragi_context.da_layout,
        version: 1,
        network_id,
        mode,
        authorization,
        committee,
        leader_seed,
    };
    match validation {
        Some(validation) => validation.validate_known_or_fresh(&epoch)?,
        None => epoch.validate()?,
    }
    let xmss = xmss
        .map(|keys| GenesisXmssRosterV1::bind(&epoch, keys))
        .transpose()
        .map_err(P::Error::from)?;
    Ok(AuthenticatedGenesis {
        epoch,
        metadata,
        xmss,
    })
}

mod original_policy;
pub use original_policy::{OriginalGenesisRead, OriginalGenesisReadError};

trait PolicySource {
    type Error: From<GenesisReadError>
        + From<String>
        + From<&'static str>
        + From<norito::json::Error>;

    fn read(
        &mut self,
        custom: &crate::parameter::CustomParameter,
        coordinate: (usize, usize),
    ) -> Result<(), Self::Error>;

    fn parameters(&self) -> Option<&SumeragiNposParameters>;
}

struct OrdinaryPolicy(Option<SumeragiNposParameters>);
impl PolicySource for OrdinaryPolicy {
    type Error = GenesisReadError;

    fn read(
        &mut self,
        custom: &crate::parameter::CustomParameter,
        _: (usize, usize),
    ) -> Result<(), Self::Error> {
        self.0 = Some(
            SumeragiNposParameters::from_custom_parameter(custom)?
                .ok_or("invalid signed genesis NPoS parameters")?,
        );
        Ok(())
    }

    fn parameters(&self) -> Option<&SumeragiNposParameters> {
        self.0.as_ref()
    }
}

/// Decode and validate the unique consensus metadata in an authenticated signed genesis body.
///
/// # Errors
/// Missing, duplicate, malformed or invalid current consensus metadata.
pub fn signed_genesis_consensus_metadata(
    block: &SignedBlock,
) -> Result<crate::parameter::system::ConsensusHandshakeMetadata, GenesisReadError> {
    use crate::parameter::system::{ConsensusHandshakeMetadata, consensus_metadata};
    let mut metadata = None;
    for transaction in block.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        for instruction in instructions {
            let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(custom) = set.inner() else {
                continue;
            };
            if custom.id() != &consensus_metadata::handshake_meta_id() {
                continue;
            }
            let decoded =
                norito::json::from_str::<ConsensusHandshakeMetadata>(custom.payload().get())?;
            if metadata.replace(decoded).is_some() {
                return Err(
                    "signed genesis contains more than one consensus metadata instruction".into(),
                );
            }
        }
    }
    let metadata = metadata.ok_or("signed genesis contains no consensus metadata instruction")?;
    metadata
        .validate()
        .map_err(|error| format!("invalid signed genesis consensus metadata: {error}"))?;
    Ok(metadata)
}

/// Upper bound on an independently selected signed genesis original.
pub const MAX_SIGNED_GENESIS_BYTES_V1: usize = 8 * 1024 * 1024;

/// Independently selected pins for one exact signed genesis original.
///
/// Every field must come from an authenticated source other than the genesis bytes (for
/// example a signed release manifest). `roster` is the complete genesis committee in canonical
/// order; its `3f + 1` size is enforced by [`authenticated_genesis`]. Callers may add stricter rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedGenesisPinsV1 {
    /// Exact chain label.
    pub chain_id: String,
    /// Genesis-derived network identity.
    pub network_id: NetworkId,
    /// Signed genesis header hash.
    pub genesis_hash: HashOf<BlockHeader>,
    /// SHA-256 of the exact framed signed genesis bytes.
    pub signed_genesis_sha256: [u8; 32],
    /// The genesis signing authority.
    pub genesis_public_key: PublicKey,
    /// The complete ordered genesis validator roster.
    pub roster: Vec<PeerId>,
    /// Signed consensus mode.
    pub mode: ConsensusMode,
}

/// A signed genesis original authenticated against independently selected pins.
///
/// It has no decoder: only [`authenticate_signed_genesis_v1`] constructs it.
#[derive(Clone)]
pub struct AuthenticatedSignedGenesisV1 {
    pins: SignedGenesisPinsV1,
    block: SignedBlock,
    metadata: crate::parameter::system::ConsensusHandshakeMetadata,
    epoch: ValidatorEpochContextV1,
    validators: Vec<super::FinalityValidator>,
}

impl core::fmt::Debug for AuthenticatedSignedGenesisV1 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AuthenticatedSignedGenesisV1")
            .field("network_id", &self.pins.network_id)
            .field("genesis_hash", &self.pins.genesis_hash)
            .finish_non_exhaustive()
    }
}

impl AuthenticatedSignedGenesisV1 {
    /// The pins this original was authenticated against.
    #[must_use]
    pub fn pins(&self) -> &SignedGenesisPinsV1 {
        &self.pins
    }
    /// The exact authenticated signed genesis block. Attached authoring results do not
    /// authenticate execution; that still requires native finality evidence.
    #[must_use]
    pub fn block(&self) -> &SignedBlock {
        &self.block
    }
    /// The unique signed consensus metadata.
    #[must_use]
    pub fn metadata(&self) -> &crate::parameter::system::ConsensusHandshakeMetadata {
        &self.metadata
    }
    /// The reconstructed signed genesis epoch.
    #[must_use]
    pub fn epoch(&self) -> &ValidatorEpochContextV1 {
        &self.epoch
    }
    /// The genesis committee as finality validators.
    #[must_use]
    pub fn validators(&self) -> &[super::FinalityValidator] {
        &self.validators
    }
    /// SHA-256 of the exact framed signed genesis bytes.
    #[must_use]
    pub fn signed_genesis_sha256(&self) -> [u8; 32] {
        self.pins.signed_genesis_sha256
    }
}

/// The refusal of the pinned reader's canonical encoding of the decoded block,
/// and of a finality checkpoint's resultless projection and encoding of its
/// genesis. A local refusal (an allocation, or the caller's encode-work
/// allowance) is this node's and defers; any other refusal is a block that does
/// not encode canonically.
pub(super) fn genesis_wire_error(error: &norito::Error) -> super::FinalityReadError {
    let refusal = EncodeRefusal::classify(error);
    if refusal.is_local() {
        super::FinalityReadError::Genesis(GenesisReadError::MessageUnencoded(refusal))
    } else {
        super::malformed("signed genesis cannot encode canonically").into()
    }
}

/// A registered account may need a different key parser from the authority.
/// Preserve its exact cause before reducing malformed block data to one diagnostic.
fn genesis_block_decode_error(
    error: norito::core::DecodeAttemptError,
    key_parser_unavailable: impl FnOnce(
        &norito::Error,
    ) -> Option<iroha_crypto::UnsupportedImplementation>,
) -> super::FinalityReadError {
    use norito::core::DecodeAttemptErrorKind;
    match error.kind() {
        DecodeAttemptErrorKind::Allocator | DecodeAttemptErrorKind::EnclosingLimit => {
            super::FinalityReadError::DecodeResource(error)
        }
        DecodeAttemptErrorKind::Invalid => match key_parser_unavailable(error.error()) {
            Some(original) => super::FinalityReadError::Genesis(
                GenesisReadError::CryptoImplementationUnavailable(original),
            ),
            None => super::FinalityReadError::Invalid(super::malformed(
                "signed genesis original is not an exact canonical block",
            )),
        },
    }
}

/// Authenticate one exact framed signed genesis original against independent pins.
///
/// # Errors
/// Invalid pins; bytes that differ from the pinned digest, are not one canonical
/// height-one block without a commit certificate, or carry a different hash or network;
/// malformed pre-executed output structure; anything other than the sole
/// index-zero authority signature; non-explicit or foreign-authority transactions; an invalid
/// transaction signature; or a reconstructed epoch whose mode, network or ordered committee
/// differs from the pins. Original allocator/enclosing binary limits, signed JSON
/// refusal causes, a missing crypto implementation and a signed message this node could
/// not encode remain typed in [`super::FinalityReadError`]; they are not invalid pins.
pub fn authenticate_signed_genesis_v1(
    wire: &[u8],
    pins: &SignedGenesisPinsV1,
) -> Result<AuthenticatedSignedGenesisV1, super::FinalityReadError> {
    use crate::transaction::TransactionEntrypoint;
    use iroha_crypto::Algorithm;
    use sha2::{Digest as _, Sha256};
    if wire.is_empty()
        || wire.len() > MAX_SIGNED_GENESIS_BYTES_V1
        || pins.chain_id.is_empty()
        || pins.chain_id.len() > 512
        || pins.chain_id.trim() != pins.chain_id
        || pins.chain_id.as_bytes().contains(&0)
        || pins.signed_genesis_sha256 == [0; 32]
        || pins.roster.is_empty()
        || pins.roster.windows(2).any(|peers| peers[0] >= peers[1])
        || pins.roster.iter().any(|peer| {
            !matches!(
                peer.public_key().try_algorithm(),
                Ok(Algorithm::BlsNormal | Algorithm::MlDsa)
            )
        })
    {
        return Err(super::malformed("invalid independently selected native genesis pins").into());
    }
    if <[u8; 32]>::from(Sha256::digest(wire)) != pins.signed_genesis_sha256 {
        return Err(
            super::malformed("signed genesis original differs from selected raw hash").into(),
        );
    }
    // Canonical decoding includes a streaming re-encode. Capture the first
    // refusal around this read only: the wire error alone cannot establish
    // that the encoder (rather than the source) ran out of work.
    let before = norito::core::encode_work_refusal();
    let block =
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            crate::block::decode_framed_signed_block(wire)
        })
        .map_err(|error| {
            #[cfg(all(test, sumeragi_model_mutation = "DM11"))]
            {
                // Deliberately erase only original binary refusal provenance.
                let _ = error;
                return super::FinalityReadError::Invalid(super::malformed(
                    "signed genesis original is not an exact canonical block",
                ));
            }
            #[cfg(not(all(test, sumeragi_model_mutation = "DM11")))]
            {
                if before.is_none()
                    && matches!(
                        norito::core::encode_work_refusal(),
                        Some(
                            norito::core::EncodeWorkRefusal::ByteVisits
                                | norito::core::EncodeWorkRefusal::Operations
                                | norito::core::EncodeWorkRefusal::Depth
                                | norito::core::EncodeWorkRefusal::FrameBytes
                                | norito::core::EncodeWorkRefusal::NestedScope
                        )
                    )
                    && !matches!(error.error(), norito::Error::NonCanonicalEncoding)
                {
                    return super::FinalityReadError::Genesis(GenesisReadError::MessageUnencoded(
                        EncodeRefusal::EncodeWork,
                    ));
                }
                genesis_block_decode_error(
                    error,
                    iroha_crypto::UnsupportedImplementation::from_public_key_decode_error,
                )
            }
        })?;
    if block
        .encode_wire()
        .map_err(|error| genesis_wire_error(&error))?
        != wire
        || !block.header().is_genesis()
        || block.commit_certificate().is_some()
        || block.hash() != pins.genesis_hash
        || NetworkId::from_genesis_hash(block.hash()) != pins.network_id
    {
        return Err(
            super::malformed("signed genesis differs from selected root or network").into(),
        );
    }
    // Canonical genesis authoring may retain pre-executed outputs in the exact signed body.
    // Their structural validity is required, but neither the author's signature nor this
    // reader grants execution finality. Never strip them or change the pinned root/network.
    if block.has_results() {
        block
            .validate_output_merkle_cache()
            .map_err(|_| super::malformed("signed genesis authoring outputs are not canonical"))?;
    }
    let mut signatures = block.signatures();
    let signature = signatures
        .next()
        .ok_or_else(|| super::malformed("signed genesis has no authority signature"))?;
    if signature.index() != 0 || signatures.next().is_some() {
        return Err(
            super::malformed("signed genesis requires its sole index-zero signature").into(),
        );
    }
    signature
        .signature()
        .verify_hash(&pins.genesis_public_key, pins.genesis_hash)
        .map_err(|error| match error {
            iroha_crypto::Error::UnsupportedImplementation(original) => {
                super::FinalityReadError::Genesis(
                    GenesisReadError::CryptoImplementationUnavailable(original),
                )
            }
            _ => {
                super::malformed("signed genesis signature differs from selected authority").into()
            }
        })?;
    drop(signatures);
    if block.external_entrypoint_count() == 0
        || block
            .network_entrypoints()
            .any(|entry| !matches!(entry, TransactionEntrypoint::External(_)))
    {
        return Err(
            super::malformed("signed genesis requires only explicit signed transactions").into(),
        );
    }
    for transaction in block.external_transactions() {
        if transaction
            .authority()
            .bind_signer_key(&pins.genesis_public_key)
            .is_err()
            || transaction.domain() != &TransactionDomain::Genesis
        {
            return Err(super::malformed(
                "genesis transaction differs from selected authority or domain",
            )
            .into());
        }
        transaction.verify_signature().map_err(|error| {
            match GenesisReadError::from_transaction_signature(error) {
                local if local.is_local() => super::FinalityReadError::Genesis(local),
                _ => super::malformed("signed genesis transaction signature is invalid").into(),
            }
        })?;
    }
    // Native epoch validation verifies canonical BLS keys, all proofs of possession,
    // signed current metadata and the complete signed genesis authority generation.
    let AuthenticatedGenesis {
        epoch, metadata, ..
    } = authenticated_genesis(&block).map_err(|error| match error {
        GenesisReadError::Json(error) => {
            #[cfg(all(test, sumeragi_model_mutation = "DM12"))]
            {
                // Deliberately erase only the original signed JSON refusal.
                let _ = error;
                super::FinalityReadError::Invalid(super::malformed(
                    "signed genesis native epoch is invalid",
                ))
            }
            #[cfg(not(all(test, sumeragi_model_mutation = "DM12")))]
            super::FinalityReadError::Genesis(GenesisReadError::Json(error))
        }
        GenesisReadError::Invalid(_) => super::FinalityReadError::Invalid(super::malformed(
            "signed genesis native epoch is invalid",
        )),
        local @ (GenesisReadError::CryptoImplementationUnavailable(_)
        | GenesisReadError::MessageUnencoded(_)) => super::FinalityReadError::Genesis(local),
    })?;
    if (&epoch.mode, &epoch.network_id, epoch.committee.len())
        != (&pins.mode, &pins.network_id, pins.roster.len())
        || !epoch
            .committee
            .iter()
            .zip(&pins.roster)
            .all(|(member, peer)| &member.validator == peer)
    {
        return Err(super::malformed(
            "signed genesis epoch differs from independently selected mode or roster",
        )
        .into());
    }
    let validators: Vec<_> = epoch
        .committee
        .iter()
        .map(|member| super::FinalityValidator {
            public_key: member.validator.public_key().clone(),
            proof_of_possession: member.proof_of_possession.clone(),
        })
        .collect();
    let (crypto, _committee) = super::ProofCrypto::new(&validators)
        .map_err(|_| super::malformed("signed genesis selected native BLS roster is invalid"))?;
    #[cfg(all(test, sumeragi_model_mutation = "DM10"))]
    {
        // Restore only the duplicate canonical authentication formerly performed by
        // constructing and discarding a second verifier over this exact same body.
        let _ = authenticated_genesis(&block)?;
    }
    super::authenticated_genesis_instance(
        block.hash(),
        &pins.chain_id,
        &validators,
        &crypto,
        &epoch,
        metadata.sumeragi_context.root_scope,
    )
    .map_err(|_| super::malformed("signed genesis selected native BLS roster is invalid"))?;
    Ok(AuthenticatedSignedGenesisV1 {
        pins: pins.clone(),
        block,
        metadata,
        epoch,
        validators,
    })
}

#[cfg(all(test, feature = "pqc"))]
mod pq_policy_tests {
    use super::*;
    use crate::{
        account::AccountId,
        block::consensus::SumeragiRootScope,
        isi::InstructionBox,
        parameter::system::{SumeragiConsensusMode, consensus_metadata},
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
        transaction::TransactionBuilder,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_primitives::json::Json;

    fn resign(
        fixture: &NativeFinalityFixture,
        signer: Algorithm,
        change: impl FnOnce(&mut Vec<InstructionBox>),
    ) -> SignedBlock {
        let source = fixture.genesis().external_transactions().next().unwrap();
        let Executable::Instructions(instructions) = source.instructions() else {
            panic!("explicit fixture instructions");
        };
        let mut instructions = instructions.to_vec();
        change(&mut instructions);
        let authority = KeyPair::from_seed(vec![41; 32], signer);
        let mut builder = TransactionBuilder::new_genesis(
            AccountId::new(authority.public_key().clone()),
            source.fee_payment_intent().clone(),
        );
        builder.set_creation_time(source.creation_time());
        let signed = builder
            .with_instructions(instructions)
            .sign(authority.private_key());
        SignedBlock::try_genesis(vec![signed], authority.private_key(), None, None).unwrap()
    }

    fn set_parameter(value: CustomParameter) -> InstructionBox {
        SetParameter::new(Parameter::Custom(value)).into()
    }

    fn is_parameter(
        instruction: &InstructionBox,
        id: &crate::parameter::CustomParameterId,
    ) -> bool {
        instruction
            .as_any()
            .downcast_ref::<SetParameter>()
            .is_some_and(
                |set| matches!(set.inner(), Parameter::Custom(custom) if custom.id() == id),
            )
    }

    #[test]
    fn xmss_binds_only_once_to_the_original_pq_committee() {
        let fixture = NativeFinalityFixture::start_mldsa_npos("signed-xmss-policy");
        let n = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts()
            .0
            .committee
            .len();
        let keys: Vec<_> = (1..=n).rev().map(|seat| [seat as u8; 40]).collect();
        let parameter = xmss_parameter_v1(&keys).unwrap();
        let add = |body: &mut Vec<InstructionBox>| body.push(set_parameter(parameter.clone()));
        let signed = resign(&fixture, Algorithm::MlDsa, add);
        let authenticated = authenticated_genesis(&signed).unwrap();
        let roster = authenticated.xmss_roster().unwrap().clone();
        let (mut epoch, _) = authenticated.into_parts();
        assert_eq!(roster.for_epoch(&epoch), Some(keys.as_slice()));
        epoch.committee.swap(0, 1);
        assert!(roster.for_epoch(&epoch).is_none());
        let duplicate = resign(&fixture, Algorithm::MlDsa, |body| {
            add(body);
            add(body);
        });
        assert!(authenticated_genesis(&duplicate).is_err());
        let other_policy = resign(&fixture, Algorithm::MlDsa, |body| {
            body.push(set_parameter(pq_beacon_parameter_v1()));
            add(body);
        });
        let authenticated = authenticated_genesis(&other_policy).unwrap();
        let pq_roster = authenticated.xmss_roster().unwrap().clone();
        let (mut pq, _) = authenticated.into_parts();
        assert_eq!(pq.authorization.beacon, BeaconEpochBindingV1::PqV1);
        assert_eq!(pq_roster.for_epoch(&pq), Some(keys.as_slice()));
        assert!(roster.for_epoch(&pq).is_none());
        pq.committee.swap(0, 1);
        assert!(pq_roster.for_epoch(&pq).is_none());
        pq.committee.swap(0, 1);
        // Hold the network and seats fixed to isolate both draw substitutions.
        pq.authorization.beacon = BeaconEpochBindingV1::Bootstrap;
        assert!(pq_roster.for_epoch(&pq).is_none());
        epoch.committee.swap(0, 1);
        epoch.authorization.beacon = BeaconEpochBindingV1::PqV1;
        assert!(roster.for_epoch(&epoch).is_none());
    }

    #[test]
    fn signed_pq_beacon_and_xmss_roster_survive_native_genesis_replay() {
        let keys = [[4; 40], [1; 40], [3; 40], [2; 40]];
        let fixture = NativeFinalityFixture::start_pq_beacon_xmss_at("pq-xmss", 1000, &keys);
        let auth = authenticated_genesis(fixture.genesis()).unwrap();
        let roster = auth.xmss_roster().unwrap().clone();
        let (epoch, _) = auth.into_parts();
        assert_eq!(epoch.authorization.beacon, BeaconEpochBindingV1::PqV1);
        assert_eq!(roster.network_id(), fixture.network_id());
        assert_eq!(roster.for_epoch(&epoch), Some(keys.as_slice()));
    }

    #[test]
    fn pq_beacon_is_selected_by_one_exact_signed_parameter_only() {
        let fixture = NativeFinalityFixture::start_pq_beacon("signed-beacon-policy");
        let parameter = pq_beacon_parameter_v1();
        assert_eq!(parameter.payload().get(), r#""v1""#);
        let selected = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts()
            .0;
        assert_eq!(selected.authorization.beacon, BeaconEpochBindingV1::PqV1);
        let without = resign(&fixture, Algorithm::MlDsa, |body| {
            body.retain(|i| !is_parameter(i, parameter.id()));
        });
        let ordinary = authenticated_genesis(&without).unwrap().into_parts().0;
        assert_eq!(ordinary.committee, selected.committee);
        assert_eq!(
            ordinary.authorization.beacon,
            BeaconEpochBindingV1::Bootstrap
        );
        let duplicate = resign(&fixture, Algorithm::MlDsa, |body| {
            body.push(set_parameter(parameter.clone()));
        });
        assert!(authenticated_genesis(&duplicate).is_err());
        for invalid in [Json::new("v2"), Json::new(1_u32), Json::new(true)] {
            let changed = resign(&fixture, Algorithm::MlDsa, |body| {
                let entry = body
                    .iter_mut()
                    .find(|i| is_parameter(i, parameter.id()))
                    .unwrap();
                *entry = set_parameter(CustomParameter::new(parameter.id().clone(), invalid));
            });
            assert!(authenticated_genesis(&changed).is_err());
        }
    }

    #[test]
    fn pq_beacon_rejects_wrong_root_mode_signer_committee_and_short_genesis() {
        let fixture = NativeFinalityFixture::start_pq_beacon("signed-beacon-root");
        let root = authenticated_genesis(fixture.genesis()).unwrap();
        let mut permissioned = root.metadata();
        permissioned.mode = SumeragiConsensusMode::Permissioned;
        let mut private = root.metadata();
        private.sumeragi_context.root_scope = SumeragiRootScope::Dataspace {
            parent_network_id: fixture.network_id(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(7),
        };
        for metadata in [permissioned, private] {
            let changed = resign(&fixture, Algorithm::MlDsa, |body| {
                let id = consensus_metadata::handshake_meta_id();
                let entry = body.iter_mut().find(|i| is_parameter(i, &id)).unwrap();
                *entry = set_parameter(CustomParameter::new(id, Json::new(metadata)));
            });
            assert!(authenticated_genesis(&changed).is_err());
        }
        let classical = resign(&fixture, Algorithm::Ed25519, |_| {});
        assert!(authenticated_genesis(&classical).is_err());
        let bls =
            NativeFinalityFixture::start_with_mode("other-voters", SumeragiConsensusMode::Npos);
        let wrong_roster = resign(&bls, Algorithm::MlDsa, |body| {
            body.push(set_parameter(pq_beacon_parameter_v1()));
        });
        assert!(authenticated_genesis(&wrong_roster).is_err());
        let mut epoch = root.into_parts().0;
        epoch.authorization.last_height = 3;
        assert!(epoch.validate().is_err());
        epoch.authorization.last_height = 4;
        epoch.mode = ConsensusMode::Permissioned;
        assert!(epoch.validate().is_err());
    }
}

#[cfg(test)]
mod crypto_cause_tests {
    use super::{GenesisReadError, TransactionSignatureError};
    use iroha_crypto::{Algorithm, CryptoOperation, UnsupportedImplementation};

    // Every build that contains `iroha_core` has every crypto backend, so no test
    // build reaches these projections from real bytes; they are checked on the
    // errors the verifiers return.
    #[test]
    fn a_missing_implementation_stays_apart_from_a_refused_signature() {
        let missing = UnsupportedImplementation {
            algorithm: Algorithm::Gost3410_2012_256ParamSetA,
            operation: CryptoOperation::VerifySignature,
        };
        assert!(matches!(
            GenesisReadError::from_crypto(iroha_crypto::Error::UnsupportedImplementation(missing)),
            GenesisReadError::CryptoImplementationUnavailable(original) if original == missing
        ));
        let refused = iroha_crypto::Error::BadSignature.to_string();
        assert!(matches!(
            GenesisReadError::from_crypto(iroha_crypto::Error::BadSignature),
            GenesisReadError::Invalid(message) if message == refused
        ));
        assert!(matches!(
            GenesisReadError::from_transaction_signature(
                TransactionSignatureError::UnsupportedImplementation(missing)
            ),
            GenesisReadError::CryptoImplementationUnavailable(original) if original == missing
        ));
        let refused = TransactionSignatureError::from(iroha_crypto::Error::BadSignature);
        let text = refused.to_string();
        assert!(matches!(
            GenesisReadError::from_transaction_signature(refused),
            GenesisReadError::Invalid(message) if message == text
        ));
    }

    #[test]
    fn pinned_genesis_keeps_an_absent_registered_key_parser_apart_from_bad_bytes() {
        use crate::sumeragi_finality::FinalityReadError;
        let missing = UnsupportedImplementation {
            algorithm: Algorithm::Gost3410_2012_256ParamSetA,
            operation: CryptoOperation::ParsePublicKey,
        };
        let name = missing.algorithm.as_static_str();
        let cause =
            |error| norito::core::classify_decode_attempt(|| Err::<(), _>(error)).unwrap_err();
        let absent = super::genesis_block_decode_error(
            cause(norito::Error::UnsupportedFeature(name)),
            |error| {
                assert!(
                    matches!(error, norito::Error::UnsupportedFeature(actual) if *actual == name)
                );
                Some(missing)
            },
        );
        assert!(matches!(
            absent,
            FinalityReadError::Genesis(GenesisReadError::CryptoImplementationUnavailable(original))
                if original == missing
        ));
        assert!(matches!(
            super::genesis_block_decode_error(
                cause(norito::Error::AllocationFailed { bytes: 16 }),
                |_| panic!("allocation refusal has its own cause"),
            ),
            FinalityReadError::DecodeResource(original)
                if matches!(original.error(), norito::Error::AllocationFailed { bytes: 16 })
        ));
        for invalid in [
            norito::Error::LengthMismatch,
            norito::Error::UnsupportedFeature("layout flag"),
        ] {
            assert!(matches!(
                super::genesis_block_decode_error(
                    cause(invalid),
                    UnsupportedImplementation::from_public_key_decode_error,
                ),
                FinalityReadError::Invalid(_)
            ));
        }
    }

    /// The real refused input of unit B9: a valid genesis transaction whose
    /// signed message this node cannot encode within its encode-work allowance.
    /// Every allowance too small for the check gives the verifier's own local
    /// refusal, which the reader keeps as a local refusal; none is a verdict. A
    /// message with no canonical encoding, which every node finds, stays an
    /// invalid signature.
    #[test]
    fn a_signed_message_this_node_cannot_encode_stays_a_local_refusal() {
        use crate::{prelude::*, transaction::signed::EncodeRefusal};
        let key_pair = iroha_crypto::KeyPair::from_seed(vec![0x47; 32], Algorithm::Ed25519);
        let transaction = TransactionBuilder::new_genesis(
            AccountId::new(key_pair.public_key().clone()),
            crate::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
        .sign(key_pair.private_key());
        let under_an_allowance = |operations: usize| {
            let allowance = norito::core::EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: operations,
                max_depth: usize::MAX,
            };
            let mut outcome = None;
            let _ = norito::core::with_bounded_encode_work(allowance, || {
                outcome = Some(transaction.verify_signature());
                Ok(())
            });
            outcome.expect("the check ran inside the scope")
        };
        let mut refused = 0;
        for operations in 0.. {
            match under_an_allowance(operations) {
                Ok(()) => break,
                Err(error) => {
                    assert_eq!(
                        error,
                        TransactionSignatureError::MessageUnencoded(EncodeRefusal::EncodeWork),
                        "an allowance of {operations} operations is this node's refusal"
                    );
                    let local = GenesisReadError::from_transaction_signature(error);
                    assert!(
                        matches!(
                            local,
                            GenesisReadError::MessageUnencoded(EncodeRefusal::EncodeWork)
                        ) && local.is_local()
                    );
                    refused += 1;
                }
            }
            assert!(
                operations < 1 << 20,
                "a finite allowance verifies the signature"
            );
        }
        assert!(
            refused > 0,
            "the empty allowance cannot encode the signed message"
        );
        transaction
            .verify_signature()
            .expect("outside a scope the genesis transaction verifies");
        let completed = GenesisReadError::from_transaction_signature(
            TransactionSignatureError::MessageUnencoded(EncodeRefusal::NoCanonicalEncoding),
        );
        assert!(matches!(completed, GenesisReadError::Invalid(_)) && !completed.is_local());
        assert!(!GenesisReadError::MessageUnencoded(EncodeRefusal::NoCanonicalEncoding).is_local());
    }

    /// The pinned reader encodes the decoded genesis again to compare it with the
    /// pinned bytes. Every allowance too small for that encoding gives the
    /// encoder's own local refusal, which the reader keeps as a local refusal
    /// of this node, never a block that does not encode canonically. Outside a
    /// scope the same block encodes; a block with no canonical encoding stays
    /// invalid.
    #[test]
    fn a_genesis_wire_this_node_cannot_encode_stays_a_local_refusal() {
        use super::super::FinalityReadError;
        use crate::{prelude::*, transaction::signed::EncodeRefusal};
        let key_pair = iroha_crypto::KeyPair::from_seed(vec![0x48; 32], Algorithm::Ed25519);
        let transaction = TransactionBuilder::new_genesis(
            AccountId::new(key_pair.public_key().clone()),
            crate::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
        .sign(key_pair.private_key());
        let block = SignedBlock::genesis(vec![transaction], key_pair.private_key(), None, None);
        let wire = block
            .encode_wire()
            .expect("outside a scope the genesis encodes");
        let under_an_allowance = |operations: usize| {
            let allowance = norito::core::EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: operations,
                max_depth: usize::MAX,
            };
            let mut outcome = None;
            let _ = norito::core::with_bounded_encode_work(allowance, || {
                outcome = Some(
                    block
                        .encode_wire()
                        .map_err(|error| super::genesis_wire_error(&error)),
                );
                Ok(())
            });
            outcome.expect("the encoding ran inside the scope")
        };
        let mut refused = 0;
        for operations in 0.. {
            match under_an_allowance(operations) {
                Ok(encoded) => {
                    assert_eq!(encoded, wire);
                    break;
                }
                Err(error) => {
                    assert!(
                        matches!(
                            error,
                            FinalityReadError::Genesis(GenesisReadError::MessageUnencoded(
                                EncodeRefusal::EncodeWork
                            ))
                        ),
                        "an allowance of {operations} operations is this node's refusal: {error:?}"
                    );
                    refused += 1;
                }
            }
            assert!(
                operations < 1 << 24,
                "a finite allowance encodes the genesis"
            );
        }
        assert!(refused > 0, "the empty allowance cannot encode the genesis");
        assert!(matches!(
            super::genesis_wire_error(&norito::Error::NonCanonicalEncoding),
            FinalityReadError::Invalid(_)
        ));
    }
}
