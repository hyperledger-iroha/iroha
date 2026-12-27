//! Explicit account custody and trust for the supervised native AMX relayer.

use std::{path::PathBuf, time::Duration};

use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::consensus::SumeragiRootScope,
    transaction::{FeeChargeKind, FeePaymentIntent},
};
use iroha_model_base::chain::ChainId;

/// Node-local scheduling and durable storage for authenticated AMX obligations.
#[derive(Debug, Clone)]
pub struct AmxRelay {
    /// Existing workflow storage root; contains no signing keys.
    pub journal_dir: PathBuf,
    /// Local observation cadence, never a consensus deadline or escrow-release authority.
    pub poll_interval: Duration,
    /// Maximum source heights inspected in one service pass.
    pub max_source_heights_per_pass: usize,
    /// Maximum authenticated proof reads per destination observation.
    pub max_finality_proof_reads: usize,
    /// Ordinary carrier reservations per destination signer. Two additional slots are
    /// reserved exclusively for one handoff carrier and its contiguous effect scan.
    /// Existing admitted walks retain their full record allowance until resolved.
    pub max_pending_finality_walks: usize,
    /// Explicitly provisioned destinations; an empty list performs no relay signing.
    pub routes: Vec<AmxRelayRoute>,
}

/// An independently pinned destination root and its funded signing accounts.
#[derive(Debug, Clone)]
pub struct AmxRelayRoute {
    /// Exact genesis-lineage identity selected by the operator.
    pub network_id: NetworkId,
    /// Exact consensus chain label.
    pub chain_id: ChainId,
    /// Global or private-root binding selected independently of any status response.
    pub scope: SumeragiRootScope,
    /// Account authorized to pay for relaying; never the validator-key fallback.
    pub authority: AccountId,
    /// Explicit file-only SDK account configuration and its separate key custody.
    pub account_config: PathBuf,
    /// Separate account and SDK file reserved for private Settle and authority handoffs.
    /// Required for every private destination, absent on Global routes.
    pub recovery_account: Option<(AccountId, PathBuf)>,
    /// Canonical signed genesis bytes, checked against the independent pins below.
    pub signed_genesis: PathBuf,
    /// SHA-256 of the exact signed genesis file.
    pub signed_genesis_sha256: [u8; 32],
    /// Independently selected genesis signing authority.
    pub genesis_public_key: PublicKey,
    /// Exact signature-bound fee authorization for relay carriers.
    pub fee_payment: FeePaymentIntent,
}

impl AmxRelayRoute {
    /// Require each recovery key and SDK file to serve just one private destination.
    ///
    /// # Errors
    /// Rejects sharing a recovery identity or file with any other signing role.
    pub fn validate_recovery_isolation(routes: &[Self]) -> Result<(), &'static str> {
        let mut identities = std::collections::BTreeSet::new();
        let mut files = std::collections::BTreeSet::new();
        for route in routes {
            identities.insert(&route.authority);
            files.insert(&route.account_config);
        }
        for (identity, file) in routes
            .iter()
            .filter_map(|route| route.recovery_account.as_ref())
        {
            if !identities.insert(identity) || !files.insert(file) {
                return Err(
                    "a private recovery signer and account file must be dedicated to one route",
                );
            }
        }
        Ok(())
    }

    /// Validate payer selection before the destination's signed genesis is opened.
    ///
    /// # Errors
    /// Rejects invalid fee intents, private sponsorship, a missing private Nexus cap
    /// or a recovery account that cannot isolate the private settlement balance.
    pub fn validate_fee_authorization(&self) -> Result<(), &'static str> {
        self.fee_payment
            .validate()
            .map_err(|_| "fee_payment_json must be an exact canonical fee authorization")?;
        if matches!(self.scope, SumeragiRootScope::Dataspace { .. })
            && self.recovery_account.is_none()
        {
            return Err("private routes require recovery_authority and recovery_account_config");
        }
        if let Some((account, path)) = &self.recovery_account
            && (self.scope == SumeragiRootScope::Global
                || account == &self.authority
                || path.as_os_str().is_empty()
                || path == &self.account_config)
        {
            return Err("private recovery requires a distinct funded authority and account file");
        }
        if matches!(self.scope, SumeragiRootScope::Dataspace { .. })
            && (self.fee_payment.sponsor_program().is_some()
                || !self
                    .fee_payment
                    .charge_limits()
                    .iter()
                    .any(|limit| limit.kind() == FeeChargeKind::Nexus))
        {
            return Err("private fee_payment_json requires an authority-paid positive Nexus limit");
        }
        Ok(())
    }
}

impl Default for AmxRelay {
    fn default() -> Self {
        use crate::parameters::defaults::amx_relay as defaults;
        Self {
            journal_dir: PathBuf::from(defaults::JOURNAL_DIR),
            poll_interval: Duration::from_millis(defaults::POLL_INTERVAL_MS),
            max_source_heights_per_pass: defaults::MAX_SOURCE_HEIGHTS_PER_PASS,
            max_finality_proof_reads: defaults::MAX_FINALITY_PROOF_READS,
            max_pending_finality_walks: defaults::PENDING_FINALITY_WALKS,
            routes: Vec::new(),
        }
    }
}
