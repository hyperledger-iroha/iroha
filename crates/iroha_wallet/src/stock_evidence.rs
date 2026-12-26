//! Portable Stock reads. Only the policy comes from the wallet's trust store.
//! A publisher can be an untrusted cache of publicly verifiable artifacts.
use super::{
    CommittedTransaction, Hash, HashOf, NetworkId, PublicKey, ReplayGameSessionV1,
    SettleStockSessionV1, Signature, StockMembershipV1, StockStatePolicyV1, StockTrustV1,
    SumeragiFinalityProof, SumeragiPqVerifierV1, TransactionEntrypoint, VerifiedStockReadV1,
    VerifiedSumeragiBlock,
};
use eyre::{Result, ensure, eyre};
use iroha_data_model::sumeragi_finality::FinalityValidator;
use norito::codec::Encode;
use std::sync::Arc;

/// Deployment trust anchors installed independently of the app and proof mirror.
/// The genesis, chain, native committee, PQ assignments and Stock epoch form one pin.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockFinalityPolicyV1")]
pub struct StockFinalityPolicyV1 {
    /// Original signed genesis frame for strict deployments. The separately
    /// tagged Taira archive carries the complete proof at height one here.
    pub genesis: Vec<u8>,
    /// Expected genesis-derived network.
    pub network: NetworkId,
    /// Exact signed genesis chain label.
    pub chain: String,
    /// Initial Global validators in native order, with proofs of possession.
    pub initial: Vec<FinalityValidator>,
    /// Initial ML-DSA-65 execution keys in voting order. Taira starts these at the handoff.
    pub initial_keys: Vec<PublicKey>,
    /// Selected State commitment and schema.
    pub schema: StockStatePolicyV1,
    /// First eligible Stock height in the selected witness epoch.
    pub first: u64,
    /// Last eligible Stock height in the selected witness epoch.
    pub last: u64,
    /// Native and independent Stock witness keys at the selected height.
    pub witnesses: Vec<(PublicKey, PublicKey)>,
}

/// An original successor. Only the pinned historical Taira prefix has no execution votes.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockSuccessorV1")]
pub struct StockSuccessorV1 {
    /// Original executed decision and native certificate.
    pub proof: SumeragiFinalityProof,
    /// Ordered successor keys only on a verified native epoch transition.
    pub next_keys: Option<Vec<PublicKey>>,
    /// Exact n − f ML-DSA-65 signatures in increasing slot order.
    pub votes: Vec<(u8, Signature)>,
    /// Original certified freeze at B−2 or public openings at B−1 of a
    /// signed PQ epoch. Absent everywhere else, including historical Taira.
    pub beacon: Option<Vec<u8>>,
}

/// Public, self-contained evidence from the pinned genesis through a single tip.
/// The only table and position permitted are derived from the wallet's request.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockEvidenceV1")]
pub struct StockEvidenceV1 {
    /// Height-one result for the trusted signed genesis.
    pub genesis: SumeragiFinalityProof,
    /// All decisions from height two through the claimed tip inclusive.
    pub successors: Vec<StockSuccessorV1>,
    /// Original game session.
    pub session: ReplayGameSessionV1,
    /// State membership proof for the exact canonical session.
    pub membership: StockMembershipV1,
    /// Canonical, individually signed Stock witness frames.
    pub responses: Vec<Vec<u8>>,
}

/// A checked position that future reads must extend or reproduce exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockPositionV1 {
    /// Global height.
    pub height: u64,
    /// Full SHA3-384 PQ lineage digest.
    pub digest: [u8; 48],
}

/// Authenticated output for wallet review. Does not authorize signing.
#[derive(Clone)]
pub struct StockSourceV1 {
    /// New authenticated position.
    pub tip: StockPositionV1,
    /// Creation time of the authenticated block for the caller's freshness policy.
    pub creation_time_ms: u64,
    /// Session authenticated at that height.
    pub session: ReplayGameSessionV1,
    block: VerifiedSumeragiBlock,
    trust_profile: super::StockTrustProfileV1,
    last_witness_height: u64,
    settlement: Option<SettleStockSessionV1>,
}

impl StockFinalityPolicyV1 {
    /// Maximum canonical deployment policy size.
    pub const MAX_POLICY_BYTES: usize = 34 * 1024 * 1024;
    /// Maximum size of one archive, history page or observation, in bytes.
    pub const MAX_EVIDENCE_BYTES: usize = 64 * 1024 * 1024;

    /// Authenticate the complete Global history and exact Stock row. Only the
    /// evidence may be requested from an untrusted party. The previous position
    /// is a consistency constraint, never a substitute for prefix verification.
    ///
    /// # Errors
    /// Rejects malformed or oversized frames, a missing or different prior
    /// decision, and any invalid finality, membership, history or witness data.
    pub fn read(
        policy: &[u8],
        evidence: &[u8],
        network: NetworkId,
        session_id: Hash,
        previous: Option<StockPositionV1>,
    ) -> Result<StockSourceV1> {
        let mut history = StockHistoryV1::new(policy, network, previous)?;
        let evidence: StockEvidenceV1 = decode_frame(evidence)?;
        // A self-contained archive has its original frame bound. It need not
        // have the decision count of a single transport page.
        history.append(
            StockHistoryPageV1 {
                genesis: Some(evidence.genesis),
                successors: evidence.successors,
            },
            *history.trust.heights.end(),
        )?;
        history.verify_observation(
            StockObservationV1 {
                session: evidence.session,
                membership: evidence.membership,
                responses: evidence.responses,
            },
            session_id,
        )
    }
}

pub(super) fn decode_frame<T>(frame: &[u8]) -> Result<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    ensure!(
        (1..=StockFinalityPolicyV1::MAX_EVIDENCE_BYTES).contains(&frame.len()),
        "invalid Stock evidence frame size"
    );
    Ok(norito::decode_canonical_with_limits(
        frame,
        norito::canonical_decode_limits(frame.len()),
    )?)
}

/// A bounded run of consecutive Global decisions. Only the first page carries
/// the original genesis result. The receiver derives all heights from proofs.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockHistoryPageV1")]
pub struct StockHistoryPageV1 {
    /// Required at height one and forbidden on every subsequent page.
    pub genesis: Option<SumeragiFinalityProof>,
    /// Every subsequent decision, including its exact ordered execution quorum.
    pub successors: Vec<StockSuccessorV1>,
}

/// Witnessed row at the reader's current tip. There is no publisher-chosen
/// checkpoint, height, network, or trusted roster in this frame.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockObservationV1")]
pub struct StockObservationV1 {
    /// Original game session.
    pub session: ReplayGameSessionV1,
    /// State membership proof for the exact canonical session.
    pub membership: StockMembershipV1,
    /// Canonical, individually signed Stock witness frames.
    pub responses: Vec<Vec<u8>>,
}

/// In-process verified Global prefix. Only locally authenticated state can
/// initialize a clone. A prior position constrains replay and never skips it.
/// Retains bounded verifier state, the last proof and at most one reviewed row.
#[derive(Clone)]
pub struct StockHistoryV1 {
    trust: Arc<StockTrustV1>,
    previous: Option<StockPositionV1>,
    opening_floor: u64,
    verifier: SumeragiPqVerifierV1,
    proof: Option<Arc<SumeragiFinalityProof>>,
    approval: Option<Arc<StockSourceV1>>,
}

impl StockHistoryPageV1 {
    /// Hard limit including genesis, if present.
    pub const MAX_DECISIONS: usize = 256;

    fn count(&self) -> usize {
        self.successors.len() + usize::from(self.genesis.is_some())
    }

    /// Encode one page independently of any archive or subsequent page.
    /// The recipient must still verify the entire page on its own lineage.
    ///
    /// # Errors
    /// Rejects empty, excessive, noncontiguous or unencodable pages.
    pub fn encode_frame(&self) -> Result<Vec<u8>> {
        ensure!(
            (1..=Self::MAX_DECISIONS).contains(&self.count()),
            "invalid Stock history page count"
        );
        let mut prior = self.genesis.as_ref().map(SumeragiFinalityProof::height);
        ensure!(
            prior.is_none_or(|height| height == 1),
            "invalid Stock genesis height"
        );
        for step in &self.successors {
            let height = step.proof.height();
            ensure!(
                height > 1 && prior.is_none_or(|p| p.checked_add(1) == Some(height)),
                "invalid Stock successor height"
            );
            prior = Some(height);
        }
        encode_frame(self)
    }
}

impl StockObservationV1 {
    /// Encode an observation without retaining the original history.
    ///
    /// # Errors
    /// Rejects unencodable or oversized observations.
    pub fn encode_frame(&self) -> Result<Vec<u8>> {
        encode_frame(self)
    }
}

fn encode_frame<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>> {
    let size = norito::canonical_frame_len(value)?;
    ensure!(
        size <= StockFinalityPolicyV1::MAX_EVIDENCE_BYTES,
        "Stock evidence frame exceeds byte limit"
    );
    let frame = norito::encode_canonical(value)?;
    ensure!(frame.len() == size, "Stock frame size changed");
    Ok(frame)
}

impl StockEvidenceV1 {
    /// Split an archive into independently bounded canonical history pages.
    /// This publisher helper does not authenticate the data it encodes.
    ///
    /// # Errors
    /// Rejects invalid limits, unencodable data and any decision too large for a page.
    pub fn history_pages(&self, max_decisions: usize) -> Result<Vec<Vec<u8>>> {
        ensure!(
            (1..=StockHistoryPageV1::MAX_DECISIONS).contains(&max_decisions),
            "invalid Stock page decision limit"
        );
        let mut pages = Vec::new();
        let mut page = StockHistoryPageV1 {
            genesis: Some(self.genesis.clone()),
            successors: Vec::new(),
        };
        // Count each standalone frame once. Its header is a conservative
        // allowance for the sequence item's framing. Check the actual encoded
        // page at publication as well, including the single-decision case.
        let mut size = norito::canonical_frame_len(&page)?;
        for step in &self.successors {
            let next = norito::canonical_frame_len(step)?;
            if page.count() == max_decisions
                || size.saturating_add(next) > StockFinalityPolicyV1::MAX_EVIDENCE_BYTES
            {
                pages.push(page.encode_frame()?);
                page.genesis = None;
                page.successors.clear();
                size = norito::canonical_frame_len(&page)?;
            }
            page.successors.push(step.clone());
            size = size.saturating_add(next);
        }
        pages.push(page.encode_frame()?);
        Ok(pages)
    }

    /// Encode only the witnessed row for an independently synchronized reader.
    ///
    /// # Errors
    /// Rejects unencodable or oversized observations.
    pub fn observation_bytes(&self) -> Result<Vec<u8>> {
        let observation = StockObservationV1 {
            session: self.session.clone(),
            membership: self.membership.clone(),
            responses: self.responses.clone(),
        };
        observation.encode_frame()
    }
}

impl StockHistoryV1 {
    /// Start with the wallet's independently pinned deployment policy.
    /// A previous position is enforced at its exact height during replay.
    ///
    /// # Errors
    /// Rejects malformed policy, invalid trust anchors or an unreachable position.
    pub fn new(
        policy: &[u8],
        network: NetworkId,
        previous: Option<StockPositionV1>,
    ) -> Result<Self> {
        let pins = super::StockDeploymentPolicyV1::decode_frame(policy)?;
        ensure!(network == pins.network, "wrong Stock deployment network");
        ensure!(
            previous.is_none_or(|p| (2..=pins.last).contains(&p.height)
                && pins.activation_height().is_none_or(|h| p.height > h)),
            "invalid previous Stock position"
        );
        let (trust, verifier) = pins.checked_parts()?;
        Ok(Self {
            trust: Arc::new(trust),
            previous,
            opening_floor: previous.map_or(0, |p| p.height),
            verifier,
            proof: None,
            approval: None,
        })
    }

    /// Inclusive witness interval from the verified local policy. This is
    /// independent of both replay progress and any mirror-supplied height.
    #[must_use]
    pub fn witness_heights(&self) -> std::ops::RangeInclusive<u64> {
        self.trust.heights.clone()
    }

    /// Last processed height. Zero means empty and one is only a genesis seed.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.verifier.authenticated_height().unwrap_or(0)
    }

    /// Verify an entire page, ending no later than the caller's target height.
    /// The prefix and any retained approval are unchanged on failure.
    ///
    /// # Errors
    /// Rejects an out-of-policy target, a malformed, empty or oversized page,
    /// gaps, replay, invalid finality or divergence from the prior read.
    pub fn advance(&mut self, page: &[u8], through: u64) -> Result<u64> {
        let page: StockHistoryPageV1 = decode_frame(page)?;
        ensure!(
            (1..=StockHistoryPageV1::MAX_DECISIONS).contains(&page.count()),
            "invalid Stock history page count"
        );
        let mut staged = self.clone();
        let height = staged.append(page, through)?;
        *self = staged;
        Ok(height)
    }

    // Operate only on private, disposable state so a late error cannot install
    // even a valid part of the page or its boundary key transition.
    fn append(&mut self, page: StockHistoryPageV1, through: u64) -> Result<u64> {
        ensure!(
            through <= *self.trust.heights.end()
                && self
                    .height()
                    .checked_add(u64::try_from(page.count())?)
                    .is_some_and(|end| end <= through),
            "Stock history exceeds target or policy"
        );
        ensure!(
            page.genesis.is_some() == (self.height() == 0),
            "Stock genesis required exactly once"
        );
        if let Some(genesis) = page.genesis {
            self.verifier
                .verify_genesis(&genesis)
                .map_err(|_| eyre!("invalid Stock genesis decision"))?;
        }
        for step in page.successors {
            if self.verifier.uses_taira_archive(step.proof.height()) {
                ensure!(
                    step.next_keys.is_none() && step.votes.is_empty() && step.beacon.is_none(),
                    "historical Taira decision cannot carry execution assignments or votes"
                );
                self.verifier
                    .verify_taira_archive_step(&step.proof)
                    .map_err(|_| eyre!("invalid Taira archive decision"))?;
                continue;
            }
            let block = self
                .verifier
                .verify_with_beacon(
                    &step.proof,
                    step.next_keys.as_deref(),
                    &step.votes,
                    step.beacon.as_deref(),
                )
                .map_err(|_| eyre!("invalid Stock finality successor"))?;
            self.trust
                .check_verified_step(&self.verifier, &block, step.next_keys.as_deref())?;
            if let Some(prior) = self.previous.filter(|p| p.height == block.height()) {
                ensure!(
                    self.verifier.tip_digest() == Some(&prior.digest),
                    "Stock finality diverges from prior read"
                );
            }
            self.proof = Some(Arc::new(step.proof));
        }
        Ok(self.height())
    }

    /// Authenticate an exact session at the current tip without changing approvals.
    ///
    /// # Errors
    /// Rejects a missing or stale tip, an out-of-epoch proof, or any invalid
    /// membership, game history or witness quorum.
    pub fn authenticate(&self, observation: &[u8], session_id: Hash) -> Result<StockSourceV1> {
        self.verify_observation(decode_frame(observation)?, session_id)
    }

    fn verify_observation(
        &self,
        observation: StockObservationV1,
        session_id: Hash,
    ) -> Result<StockSourceV1> {
        let height = self.height();
        ensure!(
            self.trust.heights.contains(&height)
                && self.previous.is_none_or(|p| p.height <= height),
            "Stock height is missing, stale or outside policy"
        );
        let proof = self
            .proof
            .as_deref()
            .ok_or_else(|| eyre!("missing Stock tip"))?;
        ensure!(
            observation.session.network_id == self.trust.network
                && observation.session.session_id == session_id,
            "unexpected Stock selection"
        );
        let n = self.trust.validators.len();
        ensure!(
            observation.responses.len() == n - (n - 1) / 3,
            "wrong Stock witness count"
        );
        ensure!(
            observation.session.encode().len() <= 4 * 1024 * 1024,
            "Stock row exceeds wallet limit"
        );
        let mut collector = self
            .trust
            .prepare(
                &self.verifier,
                proof,
                &observation.membership,
                session_id,
                &observation.session,
            )?
            .collect_witnesses();
        for response in &observation.responses {
            collector.accept(response)?;
        }
        let verified = collector.finish()?;
        let creation_time_ms = verified.block.header().creation_time_ms;
        let digest = *self
            .verifier
            .tip_digest()
            .ok_or_else(|| eyre!("missing Stock lineage digest"))?;
        Ok(StockSourceV1 {
            tip: StockPositionV1 { height, digest },
            creation_time_ms,
            block: verified.block,
            trust_profile: verified.trust_profile,
            last_witness_height: verified.last_witness_height,
            settlement: verified.settlement,
            session: observation.session,
        })
    }

    /// Authenticate and retain an immutable copy of the row for a later receipt.
    /// The returned value is independent of the retained review.
    ///
    /// # Errors
    /// Authentication failure leaves any previous review intact.
    pub fn review(&mut self, observation: &[u8], session_id: Hash) -> Result<StockSourceV1> {
        let prior = self.authenticate(observation, session_id)?;
        self.opening_floor = prior.tip.height;
        self.approval = Some(Arc::new(prior.clone()));
        Ok(prior)
    }

    /// Forget the reviewed row, preserving progress and the opening replay floor.
    pub fn clear_review(&mut self) {
        self.approval = None;
    }

    /// Check the local transaction hash against successful execution at this tip.
    /// Opening requires no review. All other receipts require a retained review
    /// of the same session at an earlier position on this prefix.
    ///
    /// # Errors
    /// Rejects mismatched review, stale execution, unsuccessful or unrelated
    /// transactions and unexpected row transitions. Only success clears the review.
    pub fn receipt(
        &mut self,
        observation: &[u8],
        session_id: Hash,
        expected: HashOf<TransactionEntrypoint>,
        opening: bool,
    ) -> Result<StockSourceV1> {
        ensure!(
            opening == self.approval.is_none(),
            "unexpected Stock approval state"
        );
        let current = self.authenticate(observation, session_id)?;
        if let Some(prior) = self.approval.as_deref() {
            current.check_receipt(prior, expected)?;
        } else {
            current.check_open(self.opening_floor, expected)?;
        }
        self.opening_floor = current.tip.height;
        self.clear_review();
        Ok(current)
    }
}

impl StockSourceV1 {
    fn check_open(&self, floor: u64, expected: HashOf<TransactionEntrypoint>) -> Result<()> {
        ensure!(floor < self.tip.height, "stale opening");
        let committed = self.committed(expected)?;
        self.verified().verify_open(expected, &committed)?;
        Ok(())
    }

    fn check_receipt(&self, prior: &Self, expected: HashOf<TransactionEntrypoint>) -> Result<()> {
        ensure!(
            prior.tip.height < self.tip.height
                && prior.session.network_id == self.session.network_id
                && prior.session.session_id == self.session.session_id,
            "stale or unrelated Stock execution"
        );
        let committed = self.committed(expected)?;
        let source = prior.verified();
        let result = self.verified();
        if result.verify_recovery(&source, expected, &committed)? {
            return Ok(());
        }
        if matches!(
            source.session.phase,
            super::GamePhaseV1::Lobby | super::GamePhaseV1::Playing
        ) {
            result.verify_entry(&source, expected, &committed)?;
        } else if source.settlement.is_some() {
            result.verify_settlement(&source, expected, &committed)?;
        } else {
            result.verify_claim(&source, expected, &committed)?;
        }
        Ok(())
    }

    // Only used immediately after authentication, with no caller mutation.
    fn verified(&self) -> VerifiedStockReadV1<'_> {
        VerifiedStockReadV1 {
            session: &self.session,
            block: self.block.clone(),
            trust_profile: self.trust_profile,
            last_witness_height: self.last_witness_height,
            settlement: self.settlement.clone(),
        }
    }

    fn committed(&self, expected: HashOf<TransactionEntrypoint>) -> Result<CommittedTransaction> {
        let block = self.block.block();
        let mut matches = block
            .network_entrypoints()
            .enumerate()
            .filter(|(_, tx)| tx.hash() == expected);
        let (input, entrypoint) = matches
            .next()
            .ok_or_else(|| eyre!("approved Stock transaction not in this block"))?;
        ensure!(
            matches.next().is_none(),
            "repeated Stock transaction in execution block"
        );
        let input = u32::try_from(input)?;
        let (index, output) = block
            .network_execution_output_at(input)
            .ok_or_else(|| eyre!("missing Stock execution result"))?;
        Ok(CommittedTransaction {
            block_hash: block.hash(),
            entrypoint_hash: expected,
            entrypoint_proof: block
                .network_input_proof(input)
                .ok_or_else(|| eyre!("missing Stock input witness"))?,
            entrypoint: entrypoint.clone(),
            output_hash: HashOf::new(output),
            output_proof: block
                .output_proof(index)
                .ok_or_else(|| eyre!("missing Stock output witness"))?,
            output: output.clone(),
        })
    }
}

impl StockFinalityPolicyV1 {
    /// Check an opening transaction and its authenticated lobby at execution.
    /// Opening creates a new row and has no prior debit or session witness.
    ///
    /// # Errors
    /// Rejects an unsuccessful, unrelated or differently funded opening.
    pub fn verify_open_receipt(
        policy: &[u8],
        execution: &[u8],
        network: NetworkId,
        session_id: Hash,
        previous: Option<StockPositionV1>,
        expected: HashOf<TransactionEntrypoint>,
    ) -> Result<StockSourceV1> {
        let current = Self::read(policy, execution, network, session_id, previous)?;
        current.check_open(previous.map_or(0, |p| p.height), expected)?;
        Ok(current)
    }

    /// Check the signed transaction's successful execution and resulting game row.
    /// Supply the exact evidence retained at approval, the pinned position of
    /// that approval, and evidence ending at the transaction's execution height.
    /// The approved entrypoint hash must be calculated locally by the signer.
    ///
    /// # Errors
    /// Rejects another approval position, a divergent prefix, missing or failed
    /// execution, and any unexpected change in awards, custody or retained history.
    pub fn verify_receipt(
        policy: &[u8],
        approved: &[u8],
        execution: &[u8],
        network: NetworkId,
        session_id: Hash,
        position: StockPositionV1,
        expected: HashOf<TransactionEntrypoint>,
    ) -> Result<StockSourceV1> {
        let prior = Self::read(policy, approved, network, session_id, Some(position))?;
        ensure!(prior.tip == position, "Stock approval position changed");
        let current = Self::read(policy, execution, network, session_id, Some(position))?;
        current.check_receipt(&prior, expected)?;
        Ok(current)
    }
}
