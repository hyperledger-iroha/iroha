//! Direct quorum-certified execution results for light clients.
//!
//! A signed genesis fixes the first epoch's complete authority and height interval.
//! Each incumbent boundary quorum certifies the next interval and ordered roster.
//! Intermediate ordinary blocks are unnecessary: honest Commit voters already validate
//! execution, availability and the lag-two schedule before signing the result. This reader
//! authenticates that consensus decision; it does not manufacture full-block custody.

use super::*;
use crate::sumeragi::epoch::ValidatorEpochContextV1;

mod checkpoint;
pub use checkpoint::{MAX_COMMIT_CHECKPOINT_BYTES, SumeragiCommitCheckpointV1};
mod inclusion;
pub use inclusion::CertifiedTransactionInclusionV1;

const MAX_COMMIT_HEADER_BYTES: usize = 64 * 1024;
const MAX_COMMIT_QC_BYTES: usize = 128 * 1024;

/// Maximum canonical original certificate frame for one bounded epoch-sync response.
/// This power-of-two ceiling covers the existing 64 KiB header, 128 KiB QC and 512 KiB result
/// limits plus canonical struct/vector/schema framing. The individual component limits
/// still apply; this is a transport allocation bound, not an enlarged consensus result.
pub const MAX_COMMIT_CERTIFICATE_BYTES_V1: usize = 1024 * 1024;

/// Original native header, `CommitQC` and signed execution-result preimage, without a block body.
/// The ordered signing roster comes exclusively from independently authenticated epochs.
#[derive(
    Debug, Clone, PartialEq, Eq, Encode, Decode, iroha_schema::IntoSchema, norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::SumeragiCommitCertificateV1")]
pub struct SumeragiCommitCertificateV1 {
    /// Canonical native consensus header named by the quorum certificate.
    pub consensus_header: Vec<u8>,
    /// Canonical exact-quorum Commit certificate.
    pub commit_qc: Vec<u8>,
    /// Complete canonical native execution result, including its counted event root.
    pub result_preimage: Vec<u8>,
}

impl SumeragiCommitCertificateV1 {
    /// Encode bounded canonical original components without authenticating their signatures.
    ///
    /// # Errors
    /// Rejects noncanonical native components, malformed execution or an oversized frame.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, FinalityReadError> {
        self.originals()?;
        need(
            norito::canonical_frame_len(self).map_err(malformed)?
                <= MAX_COMMIT_CERTIFICATE_BYTES_V1,
            "compact certificate frame exceeds bound",
        )?;
        Ok(norito::encode_canonical(self).map_err(malformed)?)
    }

    /// Decode bounded canonical original DATA; only native BLS verification grants authority.
    ///
    /// # Errors
    /// Rejects oversized or noncanonical outer/inner frames and malformed native execution.
    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, FinalityReadError> {
        need(
            !bytes.is_empty() && bytes.len() <= MAX_COMMIT_CERTIFICATE_BYTES_V1,
            "compact certificate frame exceeds bound",
        )?;
        let certificate: Self = norito::decode_canonical_for_admission(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(FinalityReadError::from)?;
        certificate.originals()?;
        Ok(certificate)
    }

    /// Unauthenticated header height, usable only as an original-data lookup selector.
    ///
    /// # Errors
    /// Rejects missing, oversized or noncanonical native header data.
    pub fn height(&self) -> Result<u64, FinalityReadError> {
        Ok(self.header()?.height)
    }

    /// Unauthenticated numeric epoch, usable only to look up already selected authority.
    ///
    /// # Errors
    /// Rejects missing, oversized or noncanonical native header data.
    pub fn epoch_id(&self) -> Result<u64, FinalityReadError> {
        Ok(self.header()?.epoch.epoch)
    }

    /// Unauthenticated `CommitQC` block identity, usable only to recheck retained custody.
    ///
    /// Every original component is decoded, but no signature is verified. Only a reader's
    /// BLS verification binds this value to the native header that it names.
    ///
    /// # Errors
    /// Rejects missing, oversized or noncanonical native components.
    pub fn qc_block_hash(&self) -> Result<Hash32, FinalityReadError> {
        Ok(self.originals()?.1.block_hash)
    }

    fn header(&self) -> Result<CoreHeader, FinalityReadError> {
        self.validate_shape()?;
        norito::decode_canonical_for_admission(
            &self.consensus_header,
            norito::canonical_decode_limits(self.consensus_header.len()),
        )
        .map_err(FinalityReadError::from)
    }

    fn originals(&self) -> Result<(CoreHeader, Qc, CertifiedResultV1), FinalityReadError> {
        let header = self.header()?;
        let qc = norito::decode_canonical_for_admission(
            &self.commit_qc,
            norito::canonical_decode_limits(self.commit_qc.len()),
        )
        .map_err(FinalityReadError::from)?;
        // This verifier is constructed only from an authenticated Global root. A compact
        // certificate has no original Iroha block timestamp for C5; the native quorum binds X.
        let commitment =
            CertifiedResultV1::decode(&self.result_preimage, CertifiedResultScope::TairaGlobal)
                .map_err(FinalityReadError::from)?;
        Ok((header, qc, commitment))
    }

    /// Retain the original certificate from an independently verified non-genesis block.
    ///
    /// # Errors
    /// Genesis has no `CommitQC`; malformed or oversized original components are rejected.
    pub fn from_verified(block: &VerifiedSumeragiBlock) -> Result<Self, FinalityError> {
        need(block.height() >= 2, "genesis has no Commit certificate")?;
        Self::from_block(block.block())
    }

    /// Extract original certificate DATA from one structurally checked global full proof.
    ///
    /// This does not authenticate the offered committee. The selected compact reader must
    /// verify the returned certificate against its signed-genesis-rooted epoch authority.
    ///
    /// # Errors
    /// Rejects genesis, malformed canonical blocks, substituted execution or invalid certificates.
    pub fn from_proof(proof: &SumeragiFinalityProof) -> Result<Self, FinalityReadError> {
        need(proof.height() >= 2, "genesis has no Commit certificate")?;
        let decoded = proof.decode_checked(CertifiedResultScope::TairaGlobal)?;
        Self::from_block(&decoded.block).map_err(Into::into)
    }

    fn from_block(block: &SignedBlock) -> Result<Self, FinalityError> {
        let certificate = block
            .commit_certificate()
            .ok_or_else(|| FinalityError("block has no embedded Commit certificate".into()))?;
        let value = Self {
            consensus_header: certificate.consensus_header().to_vec(),
            commit_qc: certificate.commit_qc().to_vec(),
            result_preimage: certificate.result_preimage().to_vec(),
        };
        value.validate_shape()?;
        Ok(value)
    }

    /// Check finite component lengths without authenticating any signed statement.
    ///
    /// # Errors
    /// Missing or oversized components are rejected before native decoding.
    pub fn validate_shape(&self) -> Result<(), FinalityError> {
        for (bytes, limit) in [
            (&self.consensus_header, MAX_COMMIT_HEADER_BYTES),
            (&self.commit_qc, MAX_COMMIT_QC_BYTES),
            (&self.result_preimage, MAX_RESULT_PREIMAGE_BYTES),
        ] {
            need(
                !bytes.is_empty() && bytes.len() <= limit,
                "compact certificate component exceeds its bound",
            )?;
        }
        Ok(())
    }
}

/// Quorum-certified execution under a genesis-rooted, height-authorized committee.
/// No public constructor or decoder can manufacture this capability.
#[derive(Debug, Clone)]
pub struct VerifiedSumeragiCommitV1 {
    network: NetworkId,
    chain: String,
    core_hash: Hash32,
    certified_result: CertifiedResultV1,
}

impl VerifiedSumeragiCommitV1 {
    /// Original certified execution height.
    #[must_use]
    pub const fn height(&self) -> u64 {
        self.certified_result.commitment().height
    }

    /// Native consensus block identity authenticated by the BLS certificate.
    #[must_use]
    pub const fn core_hash(&self) -> Hash32 {
        self.core_hash
    }

    /// Certified execution, including its original counted event commitment.
    #[must_use]
    pub const fn execution(&self) -> &ExecutionCommitment {
        &self.certified_result.commitment().execution
    }

    /// Complete certified schedule and execution result.
    #[must_use]
    pub const fn commitment(&self) -> &ExecutionResultCommitment {
        self.certified_result.commitment()
    }

    /// Original finality header and body authenticated under the selected global root.
    #[must_use]
    pub const fn certified_result(&self) -> &CertifiedResultV1 {
        &self.certified_result
    }

    /// Match the independently selected global network and chain.
    ///
    /// # Errors
    /// A different network or chain is rejected.
    pub fn verify_global_scope(
        &self,
        network: NetworkId,
        chain: &str,
    ) -> Result<(), FinalityError> {
        need(
            self.network == network && self.chain == chain,
            "compact certificate global scope differs",
        )
    }
}

/// Native BLS light reader with authenticated epoch authority, never caller-selected rosters.
///
/// Ordinary Commit results need no history replay within their signed epoch interval.
/// Crossing an interval requires its exact final-height Commit result under the incumbent
/// quorum. Certified parameters and selection outputs rely on ordinary honest-validator
/// execution, just like the successful Load event; this is not VM reexecution.
#[derive(Debug, Clone)]
pub struct SumeragiCommitVerifierV1 {
    genesis_hash: HashOf<BlockHeader>,
    network: NetworkId,
    chain: String,
    instance: Hash32,
    initial: ValidatorEpochContextV1,
    epochs: BTreeMap<u64, ValidatorEpochContextV1>,
    // Indexed by the preparing epoch. An empty selection is itself certified,
    // so a second certificate cannot silently replace it with another election.
    selections: BTreeMap<u64, Option<crate::nexus::ValidatorCommitteePreparationV1>>,
}

impl SumeragiCommitVerifierV1 {
    /// Select the original signed global genesis and any independently verified epoch decisions.
    /// The supplied owner must already have authenticated and selected its genesis.
    ///
    /// # Errors
    /// Private roots or an inconsistent signed genesis context are rejected.
    pub fn new(native: &SumeragiFinalityVerifier) -> Result<Self, FinalityError> {
        let genesis = native.signed_genesis()?;
        need(
            matches!(
                native.root_scope(),
                crate::block::consensus::SumeragiRootScope::Global
            ),
            "compact global finality requires global signed genesis",
        )?;
        let mut epochs = BTreeMap::new();
        let mut selections = BTreeMap::new();
        let initial = native.initial_epoch();
        initial.validate().map_err(malformed)?;
        epochs.insert(initial.authorization.epoch, initial.clone());
        for decision in native
            .prior_selection
            .as_deref()
            .into_iter()
            .chain(native.decisions.values())
        {
            epochs.insert(
                decision.schedule.current.authorization.epoch,
                decision.schedule.current.clone(),
            );
            if let Some(boundary) = &decision.schedule.boundary {
                selections.insert(
                    boundary.next.authorization.epoch,
                    boundary.preparation.clone(),
                );
                epochs.insert(boundary.next.authorization.epoch, boundary.next.clone());
            }
        }
        Ok(Self {
            genesis_hash: genesis.hash(),
            network: initial.network_id,
            chain: native.chain_id().into(),
            instance: native.instance(),
            initial: initial.clone(),
            epochs,
            selections,
        })
    }

    /// Independently selected genesis-derived network.
    #[must_use]
    pub const fn network(&self) -> NetworkId {
        self.network
    }

    /// Independently selected chain label.
    #[must_use]
    pub fn chain_id(&self) -> &str {
        &self.chain
    }

    /// Earlier selecting proof needed alongside the three most recent full proofs.
    ///
    /// First verify all boundary certificates below `tip` in order. The earliest
    /// decision with an available parent is at `tip - 1`. Only its preparing
    /// epoch can carry a frozen selection from outside that recent window.
    #[must_use]
    pub fn checkpoint_selection_height(&self, tip: u64) -> Option<u64> {
        let height = tip.checked_sub(1)?;
        let first = height.checked_sub(1)?;
        self.selections
            .values()
            .rev()
            .flatten()
            .find(|selection| {
                selection.selection_height < height && height < selection.first_height
            })
            .map(|selection| selection.selection_height)
            .filter(|selection| *selection < first)
    }

    /// Produce a full restart checkpoint from native quorum-certified recent decisions.
    ///
    /// The original height-one checkpoint must name this reader's selected signed genesis.
    /// Each later decision is authenticated by this reader's exact native Commit quorum;
    /// missing epochs still require their incumbent boundary certificates first. Exactly the
    /// last three full proofs (or all heights below three) bind canonical executed bodies to
    /// those certified results. If an earlier preparation is still needed, prepend its
    /// full selecting proof to the window. Every retained successor additionally undergoes the ordinary
    /// native parent, schedule and payload-availability checks before checkpoint export.
    /// No remote checkpoint or candidate roster becomes a trust root. Success authenticates
    /// historical execution only; it does not establish fresh peer or quorum readiness.
    ///
    /// # Errors
    /// Refuses a changed genesis, missing or reordered witnesses, absent epoch authority,
    /// invalid exact-quorum certificates, substituted bodies or broken native successors.
    /// Failure leaves this reader's authenticated epochs unchanged.
    pub fn checkpoint_from_proofs(
        &mut self,
        genesis: &SumeragiFinalityCheckpoint,
        proofs: &[SumeragiFinalityProof],
    ) -> Result<SumeragiFinalityCheckpoint, FinalityReadError> {
        need(
            genesis.height() == 1
                && genesis.network_id() == self.network
                && genesis.chain_id() == self.chain
                && genesis.block_hash() == self.genesis_hash,
            "compact checkpoint requires the selected original genesis",
        )?;
        let tip = proofs
            .last()
            .ok_or_else(|| FinalityError("compact checkpoint requires recent proofs".into()))?;
        let recent = usize::try_from(tip.height().min(3)).map_err(malformed)?;
        need(
            tip.height() >= 2
                && tip.height() < u64::MAX
                && (proofs.len() == recent || (recent == 3 && proofs.len() == 4)),
            "compact checkpoint requires the exact recent proof window",
        )?;
        let first = tip.height().saturating_sub(2).max(1);
        let mut native =
            SumeragiFinalityVerifier::from_trusted_checkpoint(genesis, &self.network, &self.chain)?;
        need(
            native.initial_epoch() == &self.initial && native.instance() == self.instance,
            "compact checkpoint changes signed genesis authority",
        )?;
        native.decisions.clear();
        let mut candidate = self.clone();
        let (earlier, proofs) = proofs.split_at(proofs.len() - recent);
        if let [selection] = earlier {
            let decoded = selection.decode_checked(CertifiedResultScope::TairaGlobal)?;
            let certified =
                candidate.verify(&SumeragiCommitCertificateV1::from_block(&decoded.block)?)?;
            need(
                selection.height() < first
                    && certified.core_hash == decoded.core_hash
                    && certified.certified_result == decoded.certified_result
                    && certified
                        .commitment()
                        .schedule
                        .boundary
                        .as_ref()
                        .is_some_and(|b| b.preparation.is_some()),
                "compact checkpoint requires the exact selecting proof",
            )?;
            native.prior_selection = Some(Box::new(SumeragiFinalityVerifier::decision(&decoded)));
        }
        for (offset, proof) in proofs.iter().enumerate() {
            need(
                proof.height() == first + u64::try_from(offset).map_err(malformed)?,
                "compact checkpoint recent proofs are discontinuous",
            )?;
            let (decoded, proposal, crypto) =
                proof.decode_parts(CertifiedResultScope::TairaGlobal)?;
            if proof.height() >= 2 {
                let certificate = SumeragiCommitCertificateV1::from_block(&decoded.block)?;
                let certified = candidate.verify(&certificate)?;
                need(
                    certified.core_hash == decoded.core_hash
                        && certified.certified_result == decoded.certified_result,
                    "compact checkpoint differs from certified execution",
                )?;
            }
            // The oldest non-genesis decision is authenticated directly by its incumbent
            // quorum. All available parent edges retain the full native verifier checks.
            if proof.height() == 1 || offset > 0 {
                native.check_trusted(proof, &decoded, proposal.as_deref(), &crypto, None)?;
            }
            native
                .decisions
                .insert(proof.height(), SumeragiFinalityVerifier::decision(&decoded));
        }
        if let Some(decision) = native.decisions.get(&(first + 1)) {
            let current = &decision.schedule.current;
            let selected = native
                .selection_for(current)
                .and_then(|decision| decision.schedule.boundary.as_ref());
            need(
                selected.and_then(|boundary| boundary.preparation.as_ref())
                    == candidate
                        .selections
                        .get(&current.authorization.epoch)
                        .and_then(Option::as_ref)
                    && native.prior_selection.as_ref().is_none_or(|prior| {
                        prior
                            .schedule
                            .boundary
                            .as_ref()
                            .is_some_and(|b| b.next == *current)
                    }),
                "compact checkpoint omits or changes the selecting decision",
            )?;
        }
        let checkpoint = native.export_checkpoint(tip)?;
        *self = candidate;
        Ok(checkpoint)
    }

    /// Verify one incumbent boundary and export only its authenticated successor epoch.
    ///
    /// The returned checkpoint may be restored only after native manifest custody selects
    /// its exact bytes. An ordinary certificate cannot advance synchronization. Failure leaves
    /// this reader unchanged, including when certificate verification succeeds without a boundary.
    ///
    /// # Errors
    /// Rejects malformed or forged certificates, omitted authority and non-boundary results.
    pub fn verify_epoch_boundary(
        &mut self,
        certificate: &SumeragiCommitCertificateV1,
    ) -> Result<SumeragiCommitCheckpointV1, FinalityReadError> {
        let mut candidate = self.clone();
        let verified = candidate.verify(certificate)?;
        let boundary = verified
            .commitment()
            .schedule
            .boundary
            .as_ref()
            .ok_or_else(|| FinalityError("epoch synchronization requires a boundary".into()))?;
        need(
            verified.height()
                == verified
                    .commitment()
                    .schedule
                    .current
                    .authorization
                    .last_height,
            "epoch synchronization height differs from incumbent boundary",
        )?;
        let checkpoint = candidate.export_epoch_checkpoint(boundary.next.authorization.epoch)?;
        *self = candidate;
        Ok(checkpoint)
    }

    /// Authenticate one exact `CommitQC` and install only its certified boundary successor.
    ///
    /// # Errors
    /// Missing epoch transitions, stale or substituted rosters, wrong scope, height/result
    /// bindings, noncanonical bytes, malformed schedules and invalid exact-quorum fail.
    /// A failure leaves all retained authority unchanged.
    pub fn verify(
        &mut self,
        proof: &SumeragiCommitCertificateV1,
    ) -> Result<VerifiedSumeragiCommitV1, FinalityReadError> {
        let (header, qc, certified_result) = proof.originals()?;
        let commitment = certified_result.commitment();
        let offered = &commitment.schedule.current;
        let selected = self
            .epochs
            .get(&offered.authorization.epoch)
            .ok_or_else(|| FinalityError("missing certified predecessor epoch boundary".into()))?;
        need(
            selected == offered,
            "certificate roster differs from authenticated epoch authority",
        )?;
        need(
            header.height >= 2
                && header.height >= selected.authorization.first_height
                && header.height <= selected.authorization.last_height,
            "certificate height is outside authenticated epoch authority",
        )?;
        let epoch = core_epoch(selected).map_err(malformed)?;
        let validators: Vec<_> = selected
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect();
        let (crypto, committee) = ProofCrypto::new(&validators)?;
        let core_hash = header.hash(&crypto);
        need(
            (&header.instance, &header.epoch) == (&self.instance, &epoch.id)
                && (&qc.instance, &qc.epoch) == (&self.instance, &epoch.id)
                && qc.kind == VoteKind::Commit
                && qc.height == header.height
                && qc.block_hash == core_hash
                && Some(qc.result) == result_of_preimage(&proof.result_preimage)
                && commitment.height == header.height,
            "compact certificate does not bind the selected instance, epoch and execution",
        )?;
        iroha_sumeragi::crypto::Verifier::new(&crypto, &self.instance, &epoch.id, &committee)
            .verify_qc(&qc)
            .map_err(|error| FinalityError(format!("commit certificate: {error:?}")))?;
        if let Some(boundary) = &commitment.schedule.boundary {
            preparation::validate_outcome(
                selected,
                &boundary.next,
                self.selections
                    .get(&selected.authorization.epoch)
                    .and_then(Option::as_ref),
            )?;
            let epoch = boundary.next.authorization.epoch;
            need(
                self.selections
                    .get(&epoch)
                    .is_none_or(|prior| prior == &boundary.preparation),
                "conflicting certified committee preparation",
            )?;
            if let Some(previous) = self.epochs.get(&boundary.next.authorization.epoch) {
                need(
                    previous == &boundary.next,
                    "conflicting certified epoch successor",
                )?;
            }
            self.selections.insert(epoch, boundary.preparation.clone());
            self.epochs
                .insert(boundary.next.authorization.epoch, boundary.next.clone());
        }
        Ok(VerifiedSumeragiCommitV1 {
            network: self.network,
            chain: self.chain.clone(),
            core_hash,
            certified_result,
        })
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests;
