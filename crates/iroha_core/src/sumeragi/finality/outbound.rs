//! Outbound certificates of final blocks while the committee votes with ML-DSA-65
//! (`specs/sccp.md` §3.8).
//!
//! Destinations check one BLS aggregate over the Commit preimage of a block. While validators
//! vote with BLS, the native `CommitQC` is that aggregate and this module does nothing. While
//! they vote with ML-DSA-65, each validator signs the same preimage of its *own final block*
//! once with the BLS key that signed genesis binds to its seat. `q = n - f` such shares give the
//! certificate. The preimage, the certificate and the destination relation stay the same.
//!
//! No vote, lock, timeout or block waits for this. A missing key, folder or peer only delays the
//! certificate. The rules:
//!
//! - **R1** Only a block that this node executed and holds durably is signed. No byte of a peer
//!   reaches the signer: [`OutboundBlockV1`] has no constructor but [`read_final`].
//! - **R2** The signed view is the header's `origin_view`, which the block hash binds.
//!   Validators may hold commit certificates of different views for one block.
//! - **R3** A key signs one value per height, recorded durably before the signature exists.
//! - **R4** A height needs shares only if its committee votes with ML-DSA-65 and its `X` is
//!   active.
//! - **R5** An aggregate has exactly `q` valid shares, of the lowest positions.
//! - **R6** Positions follow the ascending BLS keys of the generation, never the order of votes.
//! - **R7** An aggregate is checked as a destination checks it, against this node's own final
//!   block, before it is stored ([`CheckedAggregateV1`]).

mod inbox;
mod round;
mod seat;
pub mod service;
pub mod signer;
pub mod store;
#[cfg(any(test, feature = "iroha-core-tests"))]
pub mod test_support;
mod wire;

pub use signer::{OutboundSignerV1, enroll, enrolled_key};
pub use store::{OutboundStoreV1, SettledV1};

use std::{collections::BTreeMap, io, num::NonZeroUsize};

use iroha_crypto::{
    Algorithm,
    bls::consensus::{ConsensusDigest, aggregate, verify_public_key},
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    sumeragi_finality::certified_result::{X_LEN, body_digest, outer_result},
};
use iroha_sccp::v1::{
    committee::{KEY_LEN, SIGNATURE_LEN, quorum},
    finality::{
        COMMIT_PREIMAGE_LEN, CertificateError, QcFixedV1, commit_preimage, verify_certificate,
    },
};
use iroha_sumeragi::types::Hash32;

use super::{
    ProofError,
    pq::{native_read_error, require_ready},
};
use crate::{
    smartcontracts::isi::sccp::{read::native::governing_generation, store::committee_generations},
    state::StateReadOnly,
    sumeragi::{certified_chain::CommittedBlock, crypto::BlsCrypto},
};

/// Heights that one call reads or signs.
pub const MAX_BATCH: usize = 64;

/// Why no share or certificate is produced. Votes and blocks never depend on it.
#[derive(Debug, thiserror::Error)]
pub enum OutboundErrorV1 {
    /// Private storage is unavailable, busy or has changed ownership.
    #[error("outbound certificate storage: {0}")]
    Storage(#[from] io::Error),
    /// The signing record or a stored identity is missing, damaged or changed.
    #[error("outbound signing record is missing, damaged or changed")]
    Record,
    /// The key does not belong to the enrolled validator, or has no seat in the generation.
    #[error("outbound signing needs the enrolled BLS key of this validator's seat")]
    Identity,
    /// The folder belongs to another network.
    #[error("the outbound folder belongs to another network")]
    Network,
    /// This node holds no such final, durable block, or its records disagree.
    #[error("no matching durable final block: {0}")]
    Source(&'static str),
    /// The native reader rejected the local block or deferred acquisition.
    #[error(transparent)]
    Native(#[from] ProofError),
    /// The key has signed another value for this height, or a higher height already.
    #[error("height {0} conflicts with the durable signing record")]
    Conflict(u64),
    /// Too many signed heights still wait for their certificate.
    #[error("too many signed heights wait for their certificate")]
    Backlog,
    /// Signing, self-verification or aggregation failed.
    #[error("outbound signature: {0}")]
    Signature(#[from] iroha_crypto::Error),
    /// A destination would refuse the aggregate.
    #[error("outbound certificate: {0}")]
    Certificate(#[from] CertificateError),
}

impl OutboundErrorV1 {
    /// Whether the error is about the block that was read: a later block may still be good.
    /// The others are about this node's storage or a source that is busy for the moment.
    const fn is_of_the_block(&self) -> bool {
        match self {
            Self::Source(_) | Self::Certificate(_) => true,
            Self::Native(error) => !matches!(
                error,
                ProofError::Deferred(_) | ProofError::RetainedUnavailable(_)
            ),
            _ => false,
        }
    }
}

/// Result of this module.
pub type Result<T> = core::result::Result<T, OutboundErrorV1>;

/// One final block of this node, as destinations certify it.
///
/// Only [`read_final`] makes it, from the node's own execution receipt.
#[derive(Clone, Debug)]
pub struct OutboundBlockV1 {
    height: u64,
    instance: Hash32,
    generation: u64,
    qc: QcFixedV1,
    header: [u8; X_LEN],
    result: Hash32,
    keys: Vec<[u8; KEY_LEN]>,
}

/// What a final height needs from the shares.
#[derive(Clone, Debug)]
pub enum OutboundHeightV1 {
    /// No certificate comes from shares: BLS votes, an inactive `X`, or a pruned generation.
    Exempt(u64),
    /// The block needs `q` shares.
    Final(Box<OutboundBlockV1>),
}

/// One validator's signature over its own final block.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::sumeragi::finality::outbound::OutboundShareV1")]
pub struct OutboundShareV1 {
    /// Height of the block.
    pub height: u64,
    /// Position of the signer's BLS key in the generation.
    pub position: u8,
    /// Digest of the signed preimage.
    pub digest: [u8; 32],
    /// BLS signature over `digest`.
    pub signature: [u8; SIGNATURE_LEN],
}

/// The certificate fields that the shares add to a final block.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::sumeragi::finality::outbound::OutboundAggregateV1")]
pub struct OutboundAggregateV1 {
    /// Height of the block.
    pub height: u64,
    /// Signer set: bit `i` is position `i` of the generation.
    pub signers: u32,
    /// Aggregate signature of exactly `q` shares.
    pub signature: [u8; SIGNATURE_LEN],
}

/// An aggregate that passed the destination relation against this node's own final block (R7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckedAggregateV1(OutboundAggregateV1);

impl CheckedAggregateV1 {
    /// The checked fields.
    #[must_use]
    pub const fn get(&self) -> &OutboundAggregateV1 {
        &self.0
    }
}

impl OutboundBlockV1 {
    /// Height of the block.
    #[must_use]
    pub const fn height(&self) -> u64 {
        self.height
    }

    /// Committee generation that certifies the block.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// BLS keys of the generation in ascending order. A position is an index of this list.
    #[must_use]
    pub fn keys(&self) -> &[[u8; KEY_LEN]] {
        &self.keys
    }

    /// The signed bytes: the Commit vote preimage of `specs/sumeragi.md` §3.3.
    fn preimage(&self) -> [u8; COMMIT_PREIMAGE_LEN] {
        commit_preimage(&self.instance.0, &self.qc, self.height, &self.result.0)
    }

    /// Digest of the signed bytes.
    ///
    /// # Panics
    /// Never: the preimage carries the Commit tag and its exact length.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        *self.message().as_bytes()
    }

    fn message(&self) -> ConsensusDigest {
        ConsensusDigest::from_preimage(&self.preimage())
            .expect("a Commit preimage is an allowlisted consensus context")
    }

    /// Whether `share` is the signature of its position over this block.
    #[must_use]
    pub fn accepts(&self, share: &OutboundShareV1) -> bool {
        let message = self.message();
        share.height == self.height
            && share.digest == *message.as_bytes()
            && self
                .keys
                .get(usize::from(share.position))
                .is_some_and(|key| {
                    cfg!(all(test, sumeragi_core_mutation = "HC1155"))
                        || verify_public_key(key, &message, &share.signature)
                })
    }

    /// Aggregate the `q` lowest positions of `shares`; `None` while fewer are there (R5).
    ///
    /// Every share must have passed [`Self::accepts`]. The result is checked once more (R7).
    ///
    /// # Errors
    /// Refuses shares that do not form a certificate of this block.
    pub fn aggregate(
        &self,
        shares: &BTreeMap<u8, [u8; SIGNATURE_LEN]>,
    ) -> Result<Option<CheckedAggregateV1>> {
        let quorum =
            quorum(self.keys.len()).ok_or(OutboundErrorV1::Source("invalid generation size"))?;
        let wanted = if cfg!(all(test, sumeragi_core_mutation = "HC1154")) {
            shares.len()
        } else {
            quorum
        };
        if shares.len() < quorum {
            return Ok(None);
        }
        let mut signers = 0_u32;
        for position in shares.keys().take(wanted) {
            signers |=
                1_u32
                    .checked_shl(u32::from(*position))
                    .ok_or(OutboundErrorV1::Certificate(
                        CertificateError::SpareSignerBits,
                    ))?;
        }
        let signature = aggregate(shares.values().take(wanted))?;
        self.check(OutboundAggregateV1 {
            height: self.height,
            signers,
            signature,
        })
        .map(Some)
    }

    /// Check `aggregate` exactly as a destination does, against this node's own block (R7).
    ///
    /// # Errors
    /// Refuses another height and everything a destination refuses.
    pub fn check(&self, aggregate: OutboundAggregateV1) -> Result<CheckedAggregateV1> {
        if aggregate.height != self.height {
            return Err(OutboundErrorV1::Source("aggregate of another height"));
        }
        if cfg!(all(test, sumeragi_core_mutation = "HC1157")) {
            return Ok(CheckedAggregateV1(aggregate));
        }
        let qc = QcFixedV1 {
            signers: aggregate.signers,
            ..self.qc
        };
        let verified = verify_certificate(
            &self.instance.0,
            &qc.encode(),
            &self.header,
            &aggregate.signature,
            &self.keys,
        )?;
        if verified.result != self.result.0 {
            return Err(OutboundErrorV1::Source("certified result differs"));
        }
        Ok(CheckedAggregateV1(aggregate))
    }

    // The statement of one authenticated receipt. Whether its height needs shares is a
    // separate question, so that tests can compare this with a native BLS certificate.
    fn of_receipt(view: &impl StateReadOnly, receipt: &CommittedBlock) -> Result<Self> {
        let height = receipt.height();
        let core = receipt
            .header()
            .ok_or(OutboundErrorV1::Source("genesis has no certificate"))?;
        let instance = receipt
            .root_scope()
            .instance_id(
                &BlsCrypto::new(),
                *view.network_id(),
                view.chain_id().as_str(),
            )
            .map_err(|_| OutboundErrorV1::Source("invalid root scope"))?;
        let certified = receipt.certified_result();
        let x = certified.header();
        let body = norito::encode_canonical(certified.commitment())
            .map_err(|error| ProofError::Encoding(error.to_string()))?;
        let result_body = body_digest(&body);
        #[cfg(not(all(test, sumeragi_core_mutation = "HC1152")))]
        let signed_view = core.origin_view;
        #[cfg(all(test, sumeragi_core_mutation = "HC1152"))]
        let signed_view = tests::native_view(receipt);
        let generation = governing_generation(view.world(), height, || Ok(()))
            .map_err(|_| OutboundErrorV1::Source("no generation governs the height"))?;
        if receipt.root_scope() != SumeragiRootScope::Global
            || core.height != height
            || core.instance != instance
            || core.hash(&BlsCrypto::new()) != receipt.core_hash()
            || x.height() != height
            || x.network_id() != *view.network_id().as_bytes()
            || x.generation() != generation.generation
            || x.committee_root() != generation.committee_root
            || outer_result(x, &result_body) != receipt.result()
        {
            return Err(OutboundErrorV1::Source(
                "receipt, result and generation disagree",
            ));
        }
        Ok(Self {
            height,
            instance,
            generation: generation.generation,
            qc: QcFixedV1 {
                epoch: core.epoch.epoch,
                epoch_context: core.epoch.context.0,
                view: signed_view,
                block_hash: receipt.core_hash().0,
                result_body,
                signers: 0,
            },
            header: *x.as_bytes(),
            result: receipt.result(),
            keys: generation.keys.clone(),
        })
    }
}

/// Read the final heights `first..=last` of this node, lowest first (R1, R4).
///
/// The walk starts at the node's own executed tip or checkpoint. `ready` is asked before each
/// block is read, so that a stopping node leaves early.
///
/// # Errors
/// Refuses a range outside `2..=tip` or longer than [`MAX_BATCH`], a block that is not durable,
/// and records that disagree. A deferred read keeps its retry source in
/// [`OutboundErrorV1::Native`].
pub fn read_final(
    view: &impl StateReadOnly,
    first: u64,
    last: u64,
    ready: &dyn Fn() -> bool,
) -> Result<Vec<OutboundHeightV1>> {
    let position = |height: u64| {
        usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(OutboundErrorV1::Source("height out of range"))
    };
    let (from, to) = (position(first)?, position(last)?);
    if first < 2 || first > last {
        return Err(OutboundErrorV1::Source("height out of range"));
    }
    let end = to.get();
    let count = end - from.get() + 1;
    if count > MAX_BATCH || end > view.height() {
        return Err(OutboundErrorV1::Source("height out of range"));
    }
    let mut receipts = Vec::with_capacity(count);
    let mut failure = None;
    view.canonical_history()
        .visit_executed_backwards_from_checkpoints(
            from,
            to,
            |_, _| require_ready(ready),
            |receipt| {
                Ok(match height_of(view, &receipt) {
                    Ok(height) => {
                        receipts.push(height);
                        core::ops::ControlFlow::Continue(())
                    }
                    Err(error) => {
                        failure = Some(error);
                        core::ops::ControlFlow::Break(())
                    }
                })
            },
        )
        .map_err(native_read_error)?;
    if let Some(error) = failure {
        return Err(error);
    }
    if receipts.len() != count {
        return Err(OutboundErrorV1::Source("incomplete history walk"));
    }
    receipts.reverse();
    Ok(receipts)
}

fn height_of(view: &impl StateReadOnly, receipt: &CommittedBlock) -> Result<OutboundHeightV1> {
    require_durable(view, receipt)?;
    if needs_shares(view, receipt)? {
        OutboundBlockV1::of_receipt(view, receipt)
            .map(|block| OutboundHeightV1::Final(Box::new(block)))
    } else {
        Ok(OutboundHeightV1::Exempt(receipt.height()))
    }
}

// R1. A power failure may take back a block that is executed but not durable yet.
fn require_durable(view: &impl StateReadOnly, receipt: &CommittedBlock) -> Result<()> {
    if cfg!(all(test, sumeragi_core_mutation = "HC1151")) {
        return Ok(());
    }
    let height = usize::try_from(receipt.height())
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or(OutboundErrorV1::Source("height out of range"))?;
    let hash = receipt.block_hash();
    let durable = view
        .kura()
        .exact_durable_blocks_count()
        .map_err(|_| OutboundErrorV1::Source("durable height is unreadable"))?;
    if view.block_hashes().get(height.get() - 1) != Some(&hash)
        || durable < height.get()
        || view.kura().get_durable_block_hash(height) != Some(hash)
    {
        return Err(OutboundErrorV1::Source("the block is not durable"));
    }
    Ok(())
}

// R4. With BLS votes the native certificate is the proof; an inactive `X` is useless outside,
// and nobody can certify or read a height whose generation is pruned.
fn needs_shares(view: &impl StateReadOnly, receipt: &CommittedBlock) -> Result<bool> {
    let algorithm = receipt
        .commitment()
        .schedule
        .current
        .validator_algorithm()
        .map_err(|_| OutboundErrorV1::Source("invalid voting committee"))?;
    let pruned = committee_generations::iter(view.world())
        .next()
        .is_none_or(|(_, oldest)| oldest.start_height > receipt.height());
    Ok(
        (algorithm == Algorithm::MlDsa || cfg!(all(test, sumeragi_core_mutation = "HC1153")))
            && receipt.certified_result().header().is_active()
            && !pruned,
    )
}

#[cfg(test)]
mod chain_tests;
#[cfg(test)]
mod tests;
