//! Portable Stock reads. Only the policy comes from the wallet's trust store.
//! A publisher can be an untrusted cache of publicly verifiable artifacts.
use super::{
    CommittedTransaction, GameSessionRecordV1, Hash, HashOf, NetworkId, PublicKey,
    SettleGameSessionV1, Signature, StockMembershipV1, StockStatePolicyV1, StockTrustV1,
    SumeragiFinalityProof, SumeragiPqVerifierV1, TransactionEntrypoint, VerifiedStockReadV1,
    VerifiedSumeragiBlock,
};
use eyre::{Result, ensure, eyre};
use iroha_data_model::{block::decode_framed_signed_block, sumeragi_finality::FinalityValidator};
use norito::codec::Encode;

/// Deployment trust anchors installed independently of the app and proof mirror.
/// The genesis, chain, native committee, PQ assignments and Stock epoch form one pin.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockFinalityPolicyV1")]
pub struct StockFinalityPolicyV1 {
    /// Original signed genesis frame.
    pub genesis: Vec<u8>,
    /// Expected genesis-derived network.
    pub network: NetworkId,
    /// Exact signed genesis chain label.
    pub chain: String,
    /// Initial Global validators in native order, with proofs of possession.
    pub initial: Vec<FinalityValidator>,
    /// One dedicated ML-DSA-65 finality key for each initial validator.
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

/// A complete original successor with exactly one ordered post-quantum quorum.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockSuccessorV1")]
pub struct StockSuccessorV1 {
    /// Original executed decision and native certificate.
    pub proof: SumeragiFinalityProof,
    /// Ordered successor keys only on a verified native epoch transition.
    pub next_keys: Option<Vec<PublicKey>>,
    /// Exact n − f ML-DSA-65 signatures in increasing slot order.
    pub votes: Vec<(u8, Signature)>,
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
    pub session: GameSessionRecordV1,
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
pub struct StockSourceV1 {
    /// New authenticated position.
    pub tip: StockPositionV1,
    /// Creation time of the authenticated block for the caller's freshness policy.
    pub creation_time_ms: u64,
    /// Session authenticated at that height.
    pub session: GameSessionRecordV1,
    block: VerifiedSumeragiBlock,
    settlement: Option<SettleGameSessionV1>,
}

impl StockFinalityPolicyV1 {
    /// Maximum canonical deployment policy size.
    pub const MAX_POLICY_BYTES: usize = 34 * 1024 * 1024;
    /// Maximum canonical complete proof size for this wallet reader.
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
        ensure!(
            (1..=Self::MAX_POLICY_BYTES).contains(&policy.len())
                && (1..=Self::MAX_EVIDENCE_BYTES).contains(&evidence.len()),
            "invalid Stock frame size"
        );
        let pins: Self = norito::decode_canonical_with_limits(
            policy,
            norito::canonical_decode_limits(policy.len()),
        )?;
        ensure!(network == pins.network, "wrong Stock deployment network");
        let evidence: StockEvidenceV1 = norito::decode_canonical_with_limits(
            evidence,
            norito::canonical_decode_limits(evidence.len()),
        )?;
        pins.authenticate(evidence, session_id, previous)
    }

    fn authenticate(
        self,
        evidence: StockEvidenceV1,
        session_id: Hash,
        previous: Option<StockPositionV1>,
    ) -> Result<StockSourceV1> {
        let height = 1 + u64::try_from(evidence.successors.len())?;
        ensure!(
            height >= 2
                && (self.first..=self.last).contains(&height)
                && previous.is_none_or(|p| (2..=height).contains(&p.height)),
            "Stock height is missing, stale or outside policy"
        );
        ensure!(
            evidence.session.network_id == self.network
                && evidence.session.session_id == session_id,
            "unexpected Stock selection"
        );
        let trust = StockTrustV1::from_pinned_roster(
            self.network,
            self.chain.clone(),
            self.schema,
            self.first..=self.last,
            self.witnesses,
        )?;
        let n = trust.validators.len();
        ensure!(
            evidence.responses.len() == n - (n - 1) / 3,
            "wrong Stock witness count"
        );
        let genesis = decode_framed_signed_block(&self.genesis)
            .map_err(|_| eyre!("invalid Stock genesis"))?;
        let mut verifier = SumeragiPqVerifierV1::new(
            &genesis,
            self.network,
            &self.chain,
            self.initial,
            self.initial_keys,
        )
        .map_err(|_| eyre!("invalid Stock trust anchors"))?;
        verifier
            .verify_genesis(&evidence.genesis)
            .map_err(|_| eyre!("invalid Stock genesis decision"))?;
        for step in &evidence.successors {
            let block = verifier
                .verify(&step.proof, step.next_keys.as_deref(), &step.votes)
                .map_err(|_| eyre!("invalid Stock finality successor"))?;
            if let Some(prior) = previous.filter(|p| p.height == block.height()) {
                ensure!(
                    verifier.tip_digest() == Some(&prior.digest),
                    "Stock finality diverges from prior read"
                );
            }
        }
        let proof = &evidence
            .successors
            .last()
            .ok_or_else(|| eyre!("missing Stock tip"))?
            .proof;
        let value = evidence.session.encode();
        ensure!(
            value.len() <= 4 * 1024 * 1024,
            "Stock row exceeds wallet limit"
        );
        let mut collector = trust
            .prepare(
                &verifier,
                proof,
                &evidence.membership,
                session_id,
                &evidence.session,
            )?
            .collect_witnesses();
        for response in &evidence.responses {
            collector.accept(response)?;
        }
        let verified = collector.finish()?;
        let creation_time_ms = verified.block.header().creation_time_ms;
        let digest = *verifier
            .tip_digest()
            .ok_or_else(|| eyre!("missing Stock lineage digest"))?;
        Ok(StockSourceV1 {
            tip: StockPositionV1 { height, digest },
            creation_time_ms,
            block: verified.block,
            settlement: verified.settlement,
            session: evidence.session,
        })
    }
}

impl StockSourceV1 {
    // Only used immediately after authentication, with no caller mutation.
    fn verified(&self) -> VerifiedStockReadV1<'_> {
        VerifiedStockReadV1 {
            session: &self.session,
            block: self.block.clone(),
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
        let committed = current.committed(expected)?;
        let source = prior.verified();
        let result = current.verified();
        if source.settlement.is_some() {
            result.verify_settlement(&source, expected, &committed)?;
        } else {
            result.verify_claim(&source, expected, &committed)?;
        }
        Ok(current)
    }
}
