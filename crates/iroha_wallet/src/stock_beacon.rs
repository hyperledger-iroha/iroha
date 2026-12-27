//! Read-only qualification of a Sumeragi PQ beacon draw.
//!
//! This verifier starts with the wallet's own ML-DSA genesis and independent
//! execution keys. It never imports a committee, trusted height, computed seed
//! or purported freeze decision from a beacon service. It cannot create a
//! Stock approval or change the deployed settlement policy.

use super::{Result, StockHistoryPageV1, SumeragiPqVerifierV1, ensure, evidence, eyre};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId,
    block::SignedBlock,
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        FinalityValidator,
        pq_beacon::{OutcomeV1, Word},
    },
};

/// An independent replay of the native beacon history from signed genesis.
/// This explicitly excludes a classical history or a migration checkpoint.
pub struct StockBeaconVerifierV1 {
    reader: SumeragiPqVerifierV1,
}

impl StockBeaconVerifierV1 {
    /// Pin all authority inputs locally before accepting any evidence.
    ///
    /// # Errors
    /// Rejects foreign, permissioned, classical or unpaired roots.
    pub fn new(
        genesis: &SignedBlock,
        network: NetworkId,
        chain: &str,
        validators: Vec<FinalityValidator>,
        execution_keys: Vec<PublicKey>,
    ) -> Result<Self> {
        let reader =
            SumeragiPqVerifierV1::new(genesis, network, chain, validators, execution_keys)?;
        ensure!(
            reader.native_is_mldsa(),
            "PQ beacon requires native ML-DSA from genesis"
        );
        let initial = iroha_data_model::sumeragi_finality::authenticated_genesis(genesis)?
            .into_parts()
            .0;
        ensure!(
            initial.mode == ConsensusMode::Npos && initial.authorization.last_height >= 4,
            "ineligible PQ beacon genesis schedule"
        );
        reader.require_native_mldsa_without_bls_beacon()?;
        Ok(Self { reader })
    }

    /// Last accepted height. An invalid page or freeze leaves this unchanged.
    pub fn height(&self) -> u64 {
        self.reader.authenticated_height().unwrap_or(0)
    }

    /// Authenticate the next bounded page with native and independent execution
    /// quorums. Each sideframe travels on the exact step that requires it.
    ///
    /// # Errors
    /// A gap, repeated height, altered voter, different root, incorrect phase,
    /// absent evidence, introduced BLS pulse, or malformed freeze is refused.
    pub fn advance(&mut self, page: &[u8]) -> Result<u64> {
        let page: StockHistoryPageV1 = evidence::decode_frame(page)?;
        let count = page
            .successors
            .len()
            .checked_add(usize::from(page.genesis.is_some()))
            .ok_or_else(|| eyre!("beacon history count overflow"))?;
        ensure!(
            (1..=StockHistoryPageV1::MAX_DECISIONS).contains(&count),
            "invalid beacon history page count"
        );
        let mut staged = self.reader.clone();
        ensure!(
            page.genesis.is_some() == (self.height() == 0),
            "expected exact genesis page"
        );
        if let Some(genesis) = page.genesis {
            staged.verify_genesis(&genesis)?;
        }
        for step in page.successors {
            staged.verify_with_beacon(
                &step.proof,
                step.next_keys.as_deref(),
                &step.votes,
                step.beacon.as_deref(),
            )?;
        }
        self.reader = staged;
        Ok(self.height())
    }

    /// Latest reconstructed draw included in a verified B−1 decision.
    /// None before the first authenticated pulse.
    #[must_use]
    pub const fn last_draw(&self) -> Option<OutcomeV1> {
        self.reader.last_beacon_draw()
    }

    /// Recompute the complete draw locally from the original public rows.
    /// Different valid panels of rows may authenticate the same pulse.
    ///
    /// # Errors
    /// The certified freeze is missing or the opening is invalid.
    pub fn reconstruct(&self, opening: &[u8]) -> Result<OutcomeV1> {
        let committed = self
            .reader
            .frozen_beacon()
            .ok_or_else(|| eyre!("no certified beacon freeze"))?;
        Ok(committed.verify_opening(opening)?)
    }

    /// Compare all three claimed values against the independent reconstruction.
    /// This checks a proposed draw, without claiming its inclusion or activation.
    ///
    /// # Errors
    /// Any disagreement, including a substitution between the two seed roles.
    pub fn verify(
        &self,
        opening: &[u8],
        pulse: &Word,
        leader: &[u8; 32],
        election: &[u8; 32],
    ) -> Result<OutcomeV1> {
        let verified = self.reconstruct(opening)?;
        ensure!(
            verified.pulse() == *pulse
                && verified.leader_seed() == *leader
                && verified.election_seed() == *election,
            "beacon draw differs from the certified contributions"
        );
        Ok(verified)
    }
}

#[cfg(test)]
#[path = "stock_beacon_tests.rs"]
mod tests;
