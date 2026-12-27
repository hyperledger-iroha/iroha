//! The budget commits to the scoring rules, authorities and exact authorized transfer routes.
use super::*;
use crate::soranet::DirectoryProof;
use iroha_data_model::parameter::CustomParameter;
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoSerialize};

/// One approved relay payout route over an inclusive interval of closed epochs.
#[derive(
    Debug, Clone, JsonDeserialize, JsonSerialize, NoritoSerialize, norito::NoritoDeserialize,
)]
pub struct RelayPayoutRouteV1 {
    /// First eligible epoch.
    pub first_epoch: u32,
    /// Last eligible epoch.
    pub last_epoch: u32,
    /// Exact registered bond, including the relay identity and exit status.
    pub bond: RelayBondLedgerEntryV1,
    /// The account authorized to receive this relay's rewards.
    pub beneficiary: AccountId,
}

// Deliberately excludes the approval digest itself and the local diagnostics sink.
#[derive(NoritoSerialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::incentives::RelayRewardBudgetV1")]
struct RelayRewardBudgetV1 {
    epoch_policy: RelayEpochPolicyV1,
    policy: RelayBondPolicyV1,
    base_reward: Quantity,
    uptime_weight_per_mille: u16,
    bandwidth_weight_per_mille: u16,
    compliance_penalty_basis_points: u16,
    bandwidth_target_bytes: u128,
    treasury_account: AccountId,
    payout_routes: Vec<RelayPayoutRouteV1>,
}

/// Data retained in the local payout ledger to prevent rollback on subsequent submissions.
/// This is never a substitute for a fresh native proof.
#[derive(Debug, Clone, Copy, JsonDeserialize, JsonSerialize)]
pub struct RewardBudgetCheckpoint {
    height: u64,
    context_id: Digest32,
}

impl RelayRewardEngine {
    /// Check the independently pinned budget against the latest authenticated Global tip.
    /// The caller obtains this tip through a fresh quorum observation for each submission.
    /// Persist the returned high-water mark with the payout before submitting transfers.
    ///
    /// # Errors
    /// Rejects unverified or stale State, forks, mismatched networks and inactive approvals.
    pub fn authorize_submission(
        &self,
        proof: DirectoryProof<'_>,
        retained: Option<RewardBudgetCheckpoint>,
    ) -> Result<RewardBudgetCheckpoint, RewardConfigError> {
        let policy = &self.config.epoch_policy;
        let next = RewardBudgetCheckpoint {
            height: proof.tip.height(),
            context_id: *proof.tip.context_id().as_ref(),
        };
        if proof.network != policy.network_id
            || proof.chain != policy.chain_id
            || next.height < 2
            || retained.is_some_and(|prior| {
                next.height < prior.height
                    || (next.height == prior.height && next.context_id != prior.context_id)
            })
        {
            return Err(RewardConfigError::Finality);
        }
        proof
            .verify_parameter(&self.config.budget_parameter()?)
            .map_err(|_| RewardConfigError::Finality)?;
        Ok(next)
    }
}

impl RewardConfig {
    /// Prepare the exact custom parameter for Parliament review. This grants no authority.
    ///
    /// # Errors
    /// Rejects an invalid commitment or malformed reward configuration.
    pub fn budget_parameter(&self) -> Result<CustomParameter, RewardConfigError> {
        self.validate()?;
        let digest = self
            .budget_approval_id
            .ok_or(RewardConfigError::MissingBudgetApprovalId)?;
        Ok(CustomParameter::new(
            "soranet_reward_budget_v1"
                .parse()
                .map_err(|_| EpochError::Trust)?,
            Json::new(hex_encode(digest)),
        ))
    }

    /// Compute the candidate commitment for review. A digest derived from untrusted input
    /// does not establish authorization. Compare it to a separately obtained approval.
    pub fn budget_digest(&self) -> Result<Digest32, EpochError> {
        self.epoch_policy.validate()?;
        let observer = |account: &AccountId| {
            account.bind_signer_key(&self.epoch_policy.auditor).is_ok()
                || self.epoch_policy.measurement_verifiers.contains(account)
        };
        if !(1..=65_536).contains(&self.payout_routes.len())
            || observer(&self.treasury_account)
            || self.payout_routes.windows(2).any(|pair| {
                (pair[0].bond.relay_id, pair[0].last_epoch)
                    >= (pair[1].bond.relay_id, pair[1].first_epoch)
            })
            || self.payout_routes.iter().any(|r| {
                r.bond.relay_id == [0; 32]
                    || r.first_epoch > r.last_epoch
                    || r.bond.bond_asset_id != self.policy.bond_asset_id
                    || u64::from(r.first_epoch)
                        .checked_mul(self.epoch_policy.epoch_secs)
                        .is_none_or(|start| r.bond.bonded_since_unix > start)
                    || (u64::from(r.last_epoch) + 1)
                        .checked_mul(self.epoch_policy.epoch_secs)
                        .is_none()
                    || r.beneficiary == self.treasury_account
                    || observer(&r.beneficiary)
            })
        {
            return Err(EpochError::Trust);
        }
        let manifest = RelayRewardBudgetV1 {
            epoch_policy: self.epoch_policy.clone(),
            policy: self.policy.clone(),
            base_reward: self.base_reward.clone(),
            uptime_weight_per_mille: self.uptime_weight_per_mille,
            bandwidth_weight_per_mille: self.bandwidth_weight_per_mille,
            compliance_penalty_basis_points: self.compliance_penalty_basis_points,
            bandwidth_target_bytes: self.bandwidth_target_bytes,
            treasury_account: self.treasury_account.clone(),
            payout_routes: self.payout_routes.clone(),
        };
        let bytes = norito::encode_canonical(&manifest).map_err(|_| EpochError::Encoding)?;
        Ok(blake3::derive_key(
            "iroha.soranet.relay-reward-budget.v1",
            &bytes,
        ))
    }

    /// Look up the approved recipient and bond for one relay and epoch.
    pub fn payout_route(
        &self,
        relay: RelayId,
        epoch: u32,
    ) -> Result<&RelayPayoutRouteV1, EpochError> {
        let index = self
            .payout_routes
            .partition_point(|route| (route.bond.relay_id, route.last_epoch) < (relay, epoch));
        self.payout_routes
            .get(index)
            .filter(|route| route.bond.relay_id == relay && route.first_epoch <= epoch)
            .ok_or(EpochError::Trust)
    }
}
