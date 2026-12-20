//! Independently installed Stock trust roots. A proof, observation or network
//! response can never select the Taira exception.
use super::{
    Algorithm, PublicKey, StockFinalityPolicyV1, StockStatePolicyV1, StockTrustV1,
    SumeragiPqVerifierV1, VerifiedSumeragiBlock, is_valid_committee_size,
};
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_data_model::{
    block::decode_framed_signed_block,
    sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
    sumeragi_finality::taira_history::TairaEncodingBoundaryV1,
};

// The existing strict frame stays byte-for-byte identical. A separately
// versioned policy cannot be confused with that frame by legacy readers.
const TAIRA_TAG: &[u8] = b"iroha:stock:taira-npos:v1\0";

/// Taira-only NPoS policy. The historical prefix and beacon use BLS. The
/// selected race interval must be entirely after the voting handoff.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::TairaStockFinalityPolicyV1")]
pub struct TairaStockFinalityPolicyV1 {
    /// Canonical height-one proof in `pins.genesis`, original BLS roster,
    /// H+1 execution keys, keyed State and
    /// ordered voting/witness pairs for the selected ML-DSA race interval.
    pub pins: StockFinalityPolicyV1,
    /// Foundation and body-format pins, independent of the voting handoff.
    pub encoding: TairaEncodingBoundaryV1,
    /// Last native-only BLS decision H, authorizing ML-DSA from H+1.
    pub activation_height: u64,
    /// Externally authenticated result digest of the original decision at H.
    pub activation_result: [u8; 32],
}

/// Wallet-installed deployment type, independent of all mirror content.
#[derive(Clone)]
pub enum StockDeploymentPolicyV1 {
    /// Native ML-DSA from genesis and no BLS beacon.
    Strict(StockFinalityPolicyV1),
    /// Exact original Taira testnet with a pinned historical handoff.
    Taira(TairaStockFinalityPolicyV1),
}

impl std::ops::Deref for StockDeploymentPolicyV1 {
    type Target = StockFinalityPolicyV1;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Strict(pins) => pins,
            Self::Taira(policy) => &policy.pins,
        }
    }
}

pub(super) struct TairaBinding {
    encoding: TairaEncodingBoundaryV1,
    height: u64,
    result: [u8; 32],
    execution: Vec<PublicKey>,
}

impl StockDeploymentPolicyV1 {
    /// Require the official Taira address prefix for the tagged testnet frame.
    /// This is an extra profile constraint for SDK clients. It never replaces
    /// canonical decoding and verification of the actual signed genesis.
    ///
    /// # Errors
    /// Rejects use of a Taira exception with another network profile.
    pub fn check_network_prefix(bytes: &[u8], prefix: u16) -> Result<()> {
        ensure!(
            !bytes.starts_with(TAIRA_TAG) || prefix == 369,
            "Taira Stock policy requires the Taira network prefix"
        );
        Ok(())
    }

    /// Decode an independently installed canonical policy. This only checks
    /// framing. Use the verified constructors before acting on these pins.
    ///
    /// # Errors
    /// Rejects malformed, oversized or ambiguous policy frames.
    pub fn decode_frame(bytes: &[u8]) -> Result<Self> {
        ensure!(
            (1..=StockFinalityPolicyV1::MAX_POLICY_BYTES).contains(&bytes.len()),
            "invalid Stock policy size"
        );
        if let Some(body) = bytes.strip_prefix(TAIRA_TAG) {
            ensure!(!body.is_empty(), "missing Taira policy");
            Ok(Self::Taira(norito::decode_canonical_with_limits(
                body,
                norito::canonical_decode_limits(body.len()),
            )?))
        } else {
            Ok(Self::Strict(norito::decode_canonical_with_limits(
                bytes,
                norito::canonical_decode_limits(bytes.len()),
            )?))
        }
    }

    /// Encode the corresponding deployment frame with no changes to strict V1.
    ///
    /// # Errors
    /// Rejects unencodable or oversized frames.
    pub fn encode_frame(&self) -> Result<Vec<u8>> {
        let bytes = match self {
            Self::Strict(pins) => norito::encode_canonical(pins)?,
            Self::Taira(policy) => norito::encode_canonical_with_prefix(policy, TAIRA_TAG)?,
        };
        ensure!(
            bytes.len() <= StockFinalityPolicyV1::MAX_POLICY_BYTES,
            "invalid Stock policy size"
        );
        Ok(bytes)
    }

    /// Last historical height for the explicitly selected Taira policy.
    #[must_use]
    pub fn activation_height(&self) -> Option<u64> {
        match self {
            Self::Strict(_) => None,
            Self::Taira(policy) => Some(policy.activation_height),
        }
    }

    /// Build the witness trust root, including the immutable deployment pins.
    ///
    /// # Errors
    /// Rejects invalid genesis, policy, roster or role assignments.
    pub fn trust(&self) -> Result<StockTrustV1> {
        Ok(self.checked_parts()?.0)
    }

    /// Build a fresh verifier under this deployment's exact policy.
    ///
    /// # Errors
    /// Rejects invalid genesis, policy, roster or role assignments.
    pub fn verifier(&self) -> Result<SumeragiPqVerifierV1> {
        Ok(self.checked_parts()?.1)
    }

    /// Install matching trust and verification state in a single genesis check.
    ///
    /// # Errors
    /// Rejects invalid genesis, policy, roster or role assignments.
    pub fn checked_parts(&self) -> Result<(StockTrustV1, SumeragiPqVerifierV1)> {
        let mut trust = StockTrustV1::from_pinned_roster(
            self.network,
            self.chain.clone(),
            self.schema,
            self.first..=self.last,
            self.witnesses.clone(),
        )?;
        if let Self::Taira(policy) = self {
            ensure!(
                self.network.as_bytes() == &TAIRA_NETWORK_ID_V1
                    && self.chain == TAIRA_CHAIN_ID_V1
                    && policy.encoding.last_archived < policy.activation_height
                    && policy
                        .encoding
                        .validate(
                            self.network,
                            policy.encoding.foundation_height,
                            policy.encoding.foundation_block
                        )
                        .is_ok()
                    && self.first > policy.activation_height
                    && policy.activation_result != [0; 32]
                    && matches!(self.schema, StockStatePolicyV1::Keyed(hash) if hash != [0; 32]),
                "invalid Taira Stock network, handoff or keyed State interval"
            );
        }
        let initial = self.initial.iter().map(|member| &member.public_key);
        let (authority, verifier) = match self {
            Self::Strict(_) => {
                let genesis = decode_framed_signed_block(&self.genesis)
                    .map_err(|_| eyre!("invalid Stock genesis"))?;
                // The original signed transaction is the only source of this key.
                let authority = genesis
                    .external_transactions()
                    .next()
                    .and_then(|tx| {
                        tx.bound_authority_witness()
                            .ok()?
                            .view()
                            .single_public_key()
                            .ok()
                    })
                    .ok_or_else(|| eyre!("missing Stock genesis signing key"))?;

                trust.check_roles(&authority, initial, &self.initial_keys)?;
                let verifier = SumeragiPqVerifierV1::new(
                    &genesis,
                    self.network,
                    &self.chain,
                    self.initial.clone(),
                    self.initial_keys.clone(),
                )
                .map_err(|_| eyre!("invalid Stock trust anchors"))?;
                verifier.require_native_mldsa_without_bls_beacon()?;
                (authority, verifier)
            }
            Self::Taira(policy) => {
                let genesis = super::evidence::decode_frame(&self.genesis)
                    .wrap_err("invalid Stock genesis archive for Taira")?;
                let origin = iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1::authenticate(&genesis)?;
                let authority = origin.authority().clone();
                trust.check_historical_roles(&authority, initial)?;
                ensure!(
                    self.initial_keys.len() == self.witnesses.len()
                        && !self.initial_keys.contains(&authority)
                        && trust.independent_execution_keys(&self.initial_keys),
                    "invalid Taira execution key assignment"
                );
                let verifier = SumeragiPqVerifierV1::new_taira_archive(
                    &genesis,
                    self.network,
                    &self.chain,
                    self.initial.clone(),
                    policy.encoding,
                    (policy.activation_height, policy.activation_result),
                    self.initial_keys.clone(),
                )
                .map_err(|_| eyre!("invalid Taira Stock trust anchors"))?;
                trust.taira = Some(TairaBinding {
                    encoding: policy.encoding,
                    height: policy.activation_height,
                    result: policy.activation_result,
                    execution: self.initial_keys.clone(),
                });
                (authority, verifier)
            }
        };
        trust.genesis_authority = Some(authority);
        Ok((trust, verifier))
    }
}

impl StockTrustV1 {
    fn check_historical_roles<'a>(
        &self,
        authority: &PublicKey,
        mut committee: impl ExactSizeIterator<Item = &'a PublicKey>,
    ) -> Result<()> {
        ensure!(is_valid_committee_size(committee.len())
            && self.validators.iter().all(|(n, w)| n != authority && w != authority)
            && committee.all(|k| k != authority && k.try_algorithm().ok() == Some(Algorithm::BlsNormal)),
            "invalid Taira historical voting keys");
        Ok(())
    }

    fn check_binding(&self, verifier: &SumeragiPqVerifierV1) -> Result<()> {
        if let Some(cut) = &self.taira {
            ensure!(
                verifier.taira_encoding_boundary() == Some(&cut.encoding)
                    && verifier.taira_activation_height() == Some(cut.height)
                    && verifier.taira_activation_result() == Some(cut.result)
                    && verifier.taira_initial_execution_keys() == Some(cut.execution.as_slice()),
                "wrong Taira Stock handoff or execution assignment"
            );
        } else {
            verifier.require_native_mldsa_without_bls_beacon()?;
        }
        Ok(())
    }

    pub(super) fn require_race_verifier(&self, verifier: &SumeragiPqVerifierV1) -> Result<()> {
        self.check_binding(verifier)?;
        if self.taira.is_some() {
            verifier.require_taira_mldsa_execution()?;
        }
        Ok(())
    }

    /// Check the incumbent and any handoff after verifying this exact decision.
    /// The H+1 execution roster comes exclusively from local pins. Only later
    /// handoffs accept keys authenticated by the preceding execution quorum.
    ///
    /// # Errors
    /// Rejects mismatched deployments, heights, rosters, or conflicting roles.
    pub fn check_verified_step(
        &self,
        verifier: &SumeragiPqVerifierV1,
        block: &VerifiedSumeragiBlock,
        next_keys: Option<&[PublicKey]>,
    ) -> Result<()> {
        let authority = self
            .genesis_authority
            .as_ref()
            .ok_or_else(|| eyre!("missing Stock deployment policy"))?;
        self.check_binding(verifier)?;
        block
            .verify_global_scope(self.network, &self.chain)
            .map_err(|_| eyre!("wrong Stock consensus scope"))?;
        ensure!(
            verifier.authenticated_height() == Some(block.height()),
            "stale Stock step"
        );
        let schedule = &block.commitment().schedule;
        if self.heights.contains(&block.height()) {
            self.require_race_verifier(verifier)?;
            ensure!(
                self.matches_roster(
                    schedule
                        .current
                        .committee
                        .iter()
                        .map(|seat| seat.validator.public_key())
                ),
                "unrecognized Stock validator roster"
            );
        }
        let historical = self
            .taira
            .as_ref()
            .filter(|cut| block.height() <= cut.height);
        if historical.is_some() {
            ensure!(
                next_keys.is_none(),
                "unexpected historical execution handoff"
            );
        }
        if let Some(boundary) = &schedule.boundary {
            let next = boundary
                .next
                .committee
                .iter()
                .map(|seat| seat.validator.public_key());
            match historical {
                Some(cut) if block.height() < cut.height => {
                    self.check_historical_roles(authority, next.clone())?
                }
                Some(cut) => self.check_roles(authority, next.clone(), &cut.execution)?,
                None => self.check_roles(
                    authority,
                    next.clone(),
                    next_keys.ok_or_else(|| eyre!("missing Stock execution handoff"))?,
                )?,
            }
            if historical.is_some_and(|cut| block.height() == cut.height)
                || self
                    .heights
                    .contains(&boundary.next.authorization.first_height)
            {
                ensure!(
                    self.matches_roster(next),
                    "unrecognized Stock successor roster"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    use iroha_data_model::NetworkId;

    const TESTNET: &str =
        "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774";

    fn key(n: u8, algorithm: Algorithm) -> PublicKey {
        KeyPair::from_seed(vec![n; 32], algorithm)
            .public_key()
            .clone()
    }

    // Syntactically valid, deliberately lacks an authentic signed genesis.
    // It must round-trip as data and never install as a trust anchor.
    fn frame() -> TairaStockFinalityPolicyV1 {
        TairaStockFinalityPolicyV1 {
            pins: StockFinalityPolicyV1 {
                network: TESTNET.parse::<NetworkId>().unwrap(),
                genesis: vec![0; 8],
                chain: TAIRA_CHAIN_ID_V1.into(),
                initial: vec![],
                initial_keys: (1..=4).map(|i| key(i, Algorithm::MlDsa)).collect(),
                witnesses: (5..=8)
                    .map(|i| (key(i, Algorithm::MlDsa), key(i + 4, Algorithm::MlDsa)))
                    .collect(),
                first: 31,
                last: 33,
                schema: StockStatePolicyV1::Keyed([2; 32]),
            },
            encoding: TairaEncodingBoundaryV1 {
                network: TESTNET.parse::<NetworkId>().unwrap(),
                foundation_height: 2,
                foundation_block: iroha_crypto::HashOf::from_untyped_unchecked(
                    iroha_crypto::Hash::new(b"foundation"),
                ),
                last_archived: 20,
                archived_block: iroha_crypto::HashOf::from_untyped_unchecked(
                    iroha_crypto::Hash::new(b"archive"),
                ),
                archived_result: [1; 32],
                current_block: iroha_crypto::HashOf::from_untyped_unchecked(
                    iroha_crypto::Hash::new(b"current"),
                ),
                current_result: [2; 32],
            },
            activation_height: 30,
            activation_result: [3; 32],
        }
    }

    #[test]
    fn taira_policy_is_a_separate_canonical_frame_and_never_an_implicit_network_default() {
        let policy = frame();
        assert_eq!(policy.pins.network.as_bytes(), &TAIRA_NETWORK_ID_V1);
        let old = norito::encode_canonical(&policy.pins).unwrap();
        let strict = StockDeploymentPolicyV1::decode_frame(&old).unwrap();
        assert!(matches!(strict, StockDeploymentPolicyV1::Strict(_)));
        assert_eq!(strict.activation_height(), None);
        assert_eq!(strict.encode_frame().unwrap(), old);
        let bytes = StockDeploymentPolicyV1::Taira(policy.clone())
            .encode_frame()
            .unwrap();
        assert!(StockDeploymentPolicyV1::check_network_prefix(&bytes, 369).is_ok());
        assert!(StockDeploymentPolicyV1::check_network_prefix(&bytes, 753).is_err());
        assert!(StockDeploymentPolicyV1::check_network_prefix(&old, 753).is_ok());
        let decoded = StockDeploymentPolicyV1::decode_frame(&bytes).unwrap();
        assert_eq!(decoded.activation_height(), Some(30));
        assert_eq!(decoded.encode_frame().unwrap(), bytes);
        assert!(decoded.checked_parts().is_err());
        // No tag stripping, fallback to strict or suffix tolerance.
        let mut extra = bytes.clone();
        extra.push(0);
        let mut changed = bytes.clone();
        changed[0] ^= 1;
        let wrong = [TAIRA_TAG, old.as_slice()].concat();
        for bad in [
            &[][..],
            TAIRA_TAG,
            &changed,
            &extra,
            &wrong,
            &bytes[TAIRA_TAG.len()..],
            &bytes[..bytes.len() - 1],
        ] {
            assert!(StockDeploymentPolicyV1::decode_frame(bad).is_err());
        }
    }

    #[test]
    fn taira_checks_scope_and_keyed_interval_before_reading_genesis() {
        let valid = frame();
        let error = |p| {
            StockDeploymentPolicyV1::Taira(p)
                .checked_parts()
                .err()
                .unwrap()
                .to_string()
        };
        assert!(error(valid.clone()).contains("invalid Stock genesis"));
        let invalid: [fn(&mut TairaStockFinalityPolicyV1); 9] = [
            |p| p.pins.chain.push('x'),
            |p| {
                p.pins.network =
                    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                        iroha_crypto::Hash::new(b"foreign"),
                    ))
            },
            |p| p.activation_height = p.pins.first,
            |p| p.activation_height = 1,
            |p| p.encoding.last_archived = p.activation_height,
            |p| p.encoding.current_result = [0; 32],
            |p| p.activation_result = [0; 32],
            |p| p.pins.schema = StockStatePolicyV1::Keyed([0; 32]),
            |p| p.pins.schema = StockStatePolicyV1::World(iroha_crypto::Hash::new(b"world")),
        ];
        for change in invalid {
            let mut pins = valid.clone();
            change(&mut pins);
            assert!(error(pins).contains("invalid Taira Stock"));
        }
        let mut bad = valid.clone();
        bad.pins.witnesses[1].1 = key(15, Algorithm::BlsNormal);
        assert!(error(bad).contains("validator algorithms"));
        let mut bad = valid;
        bad.pins.witnesses[1].0 = key(15, Algorithm::BlsNormal);
        assert!(error(bad).contains("validator algorithms"));
    }
}
