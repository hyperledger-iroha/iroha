//! Exact Stock approvals inside the wallet process. The incoming payload is
//! compared with a local construction. It is never decoded into a signing plan.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{StockTrustProfileV1, VerifiedStockReadV1};
use crate::{WalletInfo, WalletStore};
use eyre::{Result, ensure, eyre};
use iroha_crypto::{Algorithm, Hash, PublicKey};
use iroha_data_model::{
    account::AccountId,
    asset::AssetDefinitionId,
    game::{GameOutcomeV1, ReplayGameSessionV1, game_winner_amounts_v1},
    isi::game::ClaimGamePayoutV1,
    nexus::FeeSponsorProgramRevisionKey,
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction, TransactionBuilder,
    },
};
use iroha_primitives::numeric::Quantity;

/// Operation selected in the wallet. A relayer may pay either fee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StockActionV1 {
    /// Apply the result of replaying the entire selected session.
    Settle,
    /// Pay the exact outstanding balance to the original owner.
    Claim {
        /// Permanent entry index.
        slot: u8,
        /// Independently selected original account.
        owner: AccountId,
        /// Full unpaid amount.
        amount: Quantity,
    },
}

/// Wallet-owned pins and finite transaction terms. Never deserialize this from
/// a Connect request. Reconstruct the selection in the trusted wallet process.
#[derive(Debug, Clone)]
pub struct StockOrderV1 {
    /// The exact wallet and network selected locally.
    pub wallet: WalletInfo,
    /// Explicit local choice. Never infer a testnet exception from a policy or peer.
    pub trust_profile: StockTrustProfileV1,
    /// Expected Stock session.
    pub session_id: Hash,
    /// Revision authorized for this review.
    pub revision: u64,
    /// Independently configured native fee and pool asset.
    pub xor_asset: AssetDefinitionId,
    /// Exact positive Nexus limit. This wallet pays it unless `sponsor` is set.
    pub max_fee: Quantity,
    /// Exact on-chain program that pays the fee instead. The ledger never falls
    /// back to the wallet. Settle and claim remain available without a sponsor.
    pub sponsor: Option<FeeSponsorProgramRevisionKey>,
    /// Creation time of this request in Unix milliseconds.
    pub creation_time_ms: u64,
    /// Maximum lifetime is two minutes.
    pub ttl_ms: u64,
    /// One locally selected instruction.
    pub action: StockActionV1,
}

/// Verified view for a trusted, synchronous wallet confirmation. No signing
/// material, caller-provided summaries or generic signing capability.
pub struct StockReviewV1<'a> {
    /// Original account selection, action, amount, fee and lifetime.
    pub order: &'a StockOrderV1,
    /// Original entrants, stake, asset, custody, liability and complete history.
    pub session: &'a ReplayGameSessionV1,
    /// Height authenticated by both the Global decision and the witness quorum.
    pub height: u64,
    /// Exact terminal result for either operation.
    pub outcome: &'a GameOutcomeV1,
    /// Original awards in permanent slot order, including zero awards.
    pub awards: &'a [Quantity],
    /// Exact native transaction signing digest.
    pub payload_hash: Hash,
}

// Keep the signing window aligned with the desktop and the requester.
// A witness authenticates a historical row, not its freshness for a new fee.
fn require_fresh_tip(block_ms: u64, now_ms: u128) -> Result<()> {
    let block_ms = u128::from(block_ms);
    ensure!(
        now_ms.saturating_sub(block_ms) <= 60_000 && block_ms.saturating_sub(now_ms) <= 5_000,
        "stale or future Stock decision"
    );
    Ok(())
}

impl StockOrderV1 {
    fn require_current(&self) -> Result<u128> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let end = self
            .creation_time_ms
            .checked_add(self.ttl_ms)
            .ok_or_else(|| eyre!("Stock expiry overflow"))?;
        ensure!(
            (1..=120_000).contains(&self.ttl_ms)
                && (u128::from(self.creation_time_ms)..u128::from(end)).contains(&now),
            "expired or invalid Stock lifetime"
        );
        Ok(now)
    }

    fn require_fresh(&self, read: &VerifiedStockReadV1<'_>) -> Result<()> {
        require_fresh_tip(
            read.block.header().creation_time_ms,
            self.require_current()?,
        )
    }

    fn require_scope(&self, read: &VerifiedStockReadV1<'_>) -> Result<()> {
        let network = &self.wallet.network;
        read.block
            .verify_global_scope(network.network_id, &network.chain_id)
            .map_err(|_| eyre!("Stock decision belongs to another wallet network"))?;
        // Check the local choice before consent and on both sides of signing.
        // The verifier already pinned the exact Taira genesis, chain and handoff.
        ensure!(
            read.trust_profile == self.trust_profile,
            "Stock trust profile differs from the wallet selection"
        );
        ensure!(
            self.trust_profile != StockTrustProfileV1::TairaTestnet
                || network.chain_discriminant == 369,
            "Taira Stock policy requires the Taira network prefix"
        );
        if self.trust_profile == StockTrustProfileV1::TairaTestnet {
            ensure!(
                self.xor_asset
                    == crate::operations::XOR_ASSET_DEFINITION.parse::<AssetDefinitionId>()?,
                "Taira Stock policy requires canonical XOR"
            );
        }
        // A receipt must follow the reviewed row. The final attested
        // height remains readable for recovery, including after a restart.
        ensure!(
            read.block.height() < read.last_witness_height,
            "Stock policy cannot verify a later execution receipt"
        );
        let row = read.session;
        ensure!(
            row.session_id == self.session_id
                && row.revision == self.revision
                && (row.network_id, &row.asset_definition) == (network.network_id, &self.xor_asset)
                && !self.max_fee.is_zero()
                && self
                    .sponsor
                    .as_ref()
                    .is_none_or(|program| program.revision != 0),
            "Stock selection, revision or fee mismatch"
        );
        self.require_fresh(read)
    }

    fn require_refresh(
        &self,
        previous: &VerifiedStockReadV1<'_>,
        current: &VerifiedStockReadV1<'_>,
    ) -> Result<()> {
        self.require_scope(current)?;
        ensure!(
            previous.session == current.session
                && previous.last_witness_height == current.last_witness_height
                && (current.block.height() > previous.block.height()
                    || (current.block.height() == previous.block.height()
                        && current.block.core_hash() == previous.block.core_hash()
                        && current.block.result() == previous.block.result())),
            "Stock state changed or finality regressed during approval"
        );
        Ok(())
    }
}

fn builder_for(
    order: &StockOrderV1,
    read: &VerifiedStockReadV1<'_>,
) -> Result<(TransactionBuilder, GameOutcomeV1, Vec<Quantity>)> {
    order.require_scope(read)?;
    let session = read.session;
    let public: PublicKey = order
        .wallet
        .public_key
        .parse()
        .map_err(|_| eyre!("invalid Stock authority"))?;
    ensure!(
        public.try_algorithm().ok() == Some(Algorithm::MlDsa),
        "Stock requires ML-DSA-65"
    );
    let limits = vec![FeeChargeLimit {
        kind: FeeChargeKind::Nexus,
        asset_definition_id: order.xor_asset.clone(),
        max_amount: order.max_fee.clone(),
    }];
    let payment = match &order.sponsor {
        None => FeePaymentIntent::authority(limits, None),
        Some(FeeSponsorProgramRevisionKey {
            program_id,
            revision,
        }) => FeePaymentIntent::sponsor(program_id.clone(), *revision, limits, None),
    };
    let mut builder = TransactionBuilder::new(session.network_id, AccountId::new(public), payment);
    builder.set_creation_time(Duration::from_millis(order.creation_time_ms));
    builder.set_ttl(Duration::from_millis(order.ttl_ms));
    let mut awards = vec![Quantity::zero(); session.participants.len()];
    let outcome = match &order.action {
        StockActionV1::Settle => {
            let settlement = read
                .settlement
                .as_ref()
                .ok_or_else(|| eyre!("Stock session already settled"))?;
            let outcome = &settlement.outcome;
            if outcome.winner_slots.is_empty() {
                awards.fill(session.stake.clone());
            } else {
                let split = game_winner_amounts_v1(
                    &session.liability,
                    outcome.winner_slots.len(),
                    session.payout_scale,
                )
                .map_err(|message| eyre!(message))?;
                for (&slot, amount) in outcome.winner_slots.iter().zip(split) {
                    awards[usize::from(slot)] = amount;
                }
            }
            builder = builder.with_instructions([settlement.clone()]);
            outcome.clone()
        }
        StockActionV1::Claim {
            slot,
            owner,
            amount,
        } => {
            read.require_claim_source()?;
            ensure!(
                !amount.is_zero()
                    && session
                        .participants
                        .get(usize::from(*slot))
                        .is_some_and(|p| p.account == *owner)
                    && session
                        .payout_claims
                        .iter()
                        .any(|c| c.slot == *slot && c.remaining == *amount),
                "Stock payment must match the full balance and original owner"
            );
            for claim in &session.payout_claims {
                awards[usize::from(claim.slot)] = claim.amount.clone();
            }
            builder = builder.with_instructions([ClaimGamePayoutV1::new(
                session.session_id,
                *slot,
                owner.clone(),
                amount.clone(),
            )]);
            session
                .result
                .clone()
                .ok_or_else(|| eyre!("missing Stock result"))?
        }
    };
    Ok((builder, outcome, awards))
}

impl WalletStore {
    /// Replay, review and sign one exact Stock payload. This never submits it.
    /// The wallet must own both callbacks, bind them to one live request and
    /// provide a fresh verified tip on every read. Refusal is final for this
    /// invocation. Only explicit confirmation of this precise digest can sign.
    ///
    /// # Errors
    /// Rejects mismatched, stale or unverified state, a different payload or
    /// account, and any failure before, during or after signing.
    pub fn approve_stock<'a>(
        &self,
        order: &StockOrderV1,
        requested_payload: &[u8],
        mut read: impl FnMut() -> Result<VerifiedStockReadV1<'a>>,
        confirm: impl FnOnce(&StockReviewV1<'_>) -> Result<Option<Hash>>,
    ) -> Result<SignedTransaction> {
        let name = &order.wallet.name;
        order.require_current()?;
        ensure!(
            self.show(name)? == order.wallet,
            "Stock wallet selection changed"
        );
        let original = read()?;
        let (builder, outcome, awards) = builder_for(order, &original)?;
        ensure!(
            builder.encode_payload() == requested_payload,
            "Stock payload differs from local replay or terms"
        );
        let payload_hash = builder.payload_hash();
        order.require_fresh(&original)?;
        let consent = confirm(&StockReviewV1 {
            order,
            session: original.session,
            height: original.block.height(),
            outcome: &outcome,
            awards: &awards,
            payload_hash,
        })?;
        ensure!(
            consent == Some(payload_hash),
            "Stock approval withheld or digest changed"
        );
        let current = read()?;
        order.require_refresh(&original, &current)?;
        let signed = {
            let config = self.load_config(name)?;
            let pinned = &order.wallet.network;
            ensure!(
                config.network_id == pinned.network_id
                    && config.chain.to_string() == pinned.chain_id
                    && config.torii_api_url.as_str() == pinned.torii_url
                    && config.account_chain_discriminant == pinned.chain_discriminant
                    && config.key_pair.public_key().to_string() == order.wallet.public_key,
                "Stock custody changed during approval"
            );
            order.require_fresh(&current)?;
            builder
                .try_sign(config.key_pair.private_key())
                .map_err(|_| eyre!("Stock signing failed"))?
        };
        signed
            .verify_signature()
            .map_err(|_| eyre!("invalid Stock signature"))?;
        let latest = read()?;
        order.require_refresh(&current, &latest)?;
        ensure!(
            self.show(name)? == order.wallet,
            "Stock wallet changed during signing"
        );
        order.require_fresh(&latest)?;
        Ok(signed)
    }
}

#[cfg(test)]
#[path = "stock_signing_tests.rs"]
mod tests;
