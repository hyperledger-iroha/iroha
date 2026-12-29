//! Signed inputs of the unique Taira origin. Byte ranges here refer only to
//! the complete, SHA-256 pinned 89,625-byte signed proposal. They are not
//! a search for JSON fragments or an admission path for any other body.

use super::*;
use crate::{
    account::AccountId,
    block::consensus::{RootFeePolicy, SumeragiRootScope},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    parameter::system::{ConsensusHandshakeMetadata, SumeragiConsensusMode},
    sumeragi::epoch::ValidatorEpochContextV1,
};

impl TairaOriginV1 {
    /// Original signed NPoS metadata including the Nexus AMX binding.
    ///
    /// # Errors
    /// Rejects an invalid handshake or a private root.
    pub fn handshake(&self) -> Result<ConsensusHandshakeMetadata, FinalityReadError> {
        let bytes = self
            .proposal
            .get(14421..15014)
            .ok_or_else(|| malformed("missing Taira handshake"))?;
        let metadata: ConsensusHandshakeMetadata =
            norito::json::from_str(std::str::from_utf8(bytes).map_err(malformed)?)
                .map_err(malformed)?;
        metadata.validate().map_err(malformed)?;
        need(
            metadata.mode == SumeragiConsensusMode::Npos
                && metadata.sumeragi_context.root_scope == SumeragiRootScope::Global,
            "wrong Taira mode or root",
        )?;
        Ok(metadata)
    }

    /// Signing algorithms recorded at genesis. A later governance decision can
    /// change account admission without altering the original membership.
    ///
    /// # Errors
    /// Rejects disagreement with the pinned signed algorithm set.
    pub fn signing_policy(&self) -> Result<CryptoAdmissionPolicyV1, FinalityReadError> {
        const ORIGINAL:&[u8]=br#"{"allowed_curve_ids":[1,3,4],"allowed_signing":["ed25519","secp256k1","bls_normal"],"default_hash":"blake2b-256","sm2_distid_default":"1234567812345678","sm_openssl_preview":false}"#;
        need(
            self.proposal.get(88875..89055) == Some(ORIGINAL),
            "Taira genesis crypto policy differs",
        )?;
        Ok(CryptoAdmissionPolicyV1::new(vec![
            Algorithm::Ed25519,
            Algorithm::Secp256k1,
            Algorithm::BlsNormal,
        ])
        .map_err(malformed)?)
    }

    /// Original signed lane policy, which created every lane of the genesis block.
    ///
    /// A retired lane loses its record in the State. Its fixed fields are still needed to
    /// verify the lane's certificates, and this policy is where they were signed.
    ///
    /// # Errors
    /// Rejects any other signed parameter than the pinned original.
    pub fn lane_policy(
        &self,
    ) -> Result<crate::sumeragi_lanes::SumeragiLanePolicy, FinalityReadError> {
        const ORIGINAL: [u8; 32] = [
            0x47, 0x77, 0x8c, 0x98, 0xcd, 0xf6, 0xbf, 0x48, 0x0e, 0xb3, 0xd1, 0xcd, 0x52, 0x8c,
            0xb7, 0x6a, 0x3f, 0x6a, 0xc6, 0xd7, 0xda, 0x33, 0xb3, 0x87, 0x5c, 0x5f, 0x25, 0x3a,
            0x83, 0x1e, 0x8c, 0x42,
        ];
        let bytes = self
            .proposal
            .get(5152..13399)
            .ok_or_else(|| malformed("missing Taira lane policy"))?;
        need(
            <[u8; 32]>::from(Sha256::digest(bytes)) == ORIGINAL,
            "Taira genesis lane policy differs",
        )?;
        Ok(
            norito::json::from_str(std::str::from_utf8(bytes).map_err(malformed)?)
                .map_err(malformed)?,
        )
    }

    /// Original root fee schedule for peer admission, with the same single
    /// controller represented by its adoption commitment. The isolated importer
    /// authenticated both the fee sink and custody literal against network 369.
    /// This value cannot replace the current ledger's ratified monetary policy.
    ///
    /// # Errors
    /// Invalid source parameter or fee identity.
    pub fn fee_policy(&self) -> Result<RootFeePolicy, FinalityReadError> {
        // The complete signed root_fees_v1 value (including both predecessor
        // account literals) is pinned independently of current ID rendering.
        const ORIGINAL: [u8; 32] = [
            0x19, 0x05, 0x6a, 0xfd, 0x94, 0x1b, 0x71, 0xd5, 0xd5, 0x2f, 0x55, 0x18, 0xc4, 0x4e,
            0xa0, 0x6e, 0x87, 0x3d, 0x3a, 0xeb, 0x2e, 0x48, 0x33, 0xdf, 0x98, 0x84, 0x96, 0x08,
            0xe2, 0xd6, 0xe0, 0x69,
        ];
        let bytes = self
            .proposal
            .get(4614..5042)
            .ok_or_else(|| malformed("missing Taira fee directive"))?;
        need(
            <[u8; 32]>::from(Sha256::digest(bytes)) == ORIGINAL,
            "Taira genesis fees differ",
        )?;
        let account = AccountId::new(
            "ed012023D3458B6F3B098A889DAC4E57ECE7A8AE3CA28E772AC8250BC019BA8D4B0566"
                .parse()
                .map_err(malformed)?,
        );
        let fees = RootFeePolicy {
            fee_asset_id: "6TEAJqbb8oEPmLncoNiMRbLEK6tw".parse().map_err(malformed)?,
            fee_sink_account_id: account.clone(),
            sponsor_vault_custody_account_id: account,
            successful_claim_fee_exempt_authorities: Default::default(),
            base_fee: "0".parse().map_err(malformed)?,
            per_byte_fee: "0".parse().map_err(malformed)?,
            per_instruction_fee: "0.001".parse().map_err(malformed)?,
            per_gas_unit_fee: "0.00005".parse().map_err(malformed)?,
        };
        fees.validate_for_scope(&SumeragiRootScope::Global)
            .map_err(malformed)?;
        Ok(fees)
    }

    /// Reproduce the predecessor's independently verified signed-parameter
    /// fingerprint from the initial scheduled configuration. The signed
    /// cadence, epoch and every lag-two parameter must reproduce its digest.
    ///
    /// # Errors
    /// Rejects any configuration not matching the predecessor admission receipt.
    pub fn config_fingerprint(&self) -> Result<Hash, FinalityReadError> {
        const EXPECTED: [u8; 32] = [
            0x26, 0x0b, 0xaf, 0x55, 0xb8, 0x6b, 0x1e, 0x2a, 0x1b, 0x65, 0x70, 0x2c, 0xe6, 0x6f,
            0xaa, 0x61, 0x92, 0x1a, 0x21, 0xee, 0x00, 0x7b, 0x2a, 0xb2, 0x42, 0xb6, 0x4f, 0x92,
            0x43, 0x3b, 0x8c, 0x41,
        ];
        let ScheduledSlot::Ready(config) = &self.genesis.schedule.next else {
            return Err(malformed("missing initial Taira schedule").into());
        };
        let encoded = norito::encode_canonical(&(
            crate::sumeragi::PROTOCOL_VERSION,
            self.initial_epoch().clone(),
            config.params.clone(),
        ))
        .map_err(malformed)?;
        let fingerprint = Hash::new_from_chunks(&[b"iroha:native-config:v1", &encoded]);
        need(
            config.height == 2
                && config.params.block_time_ms == self.handshake()?.block_cadence_ms.get()
                && <[u8; 32]>::from(fingerprint) == EXPECTED,
            "Taira signed native configuration differs",
        )?;
        Ok(fingerprint)
    }

    /// Initial signed validator configuration.
    #[must_use]
    pub fn initial_epoch(&self) -> &ValidatorEpochContextV1 {
        self.native.initial_epoch()
    }

    /// Genesis-derived Global consensus instance.
    #[must_use]
    pub fn instance(&self) -> Hash32 {
        self.native.instance()
    }

    /// Original consensus hash and result, with no fabricated height-one votes.
    #[must_use]
    pub fn genesis_decision(&self) -> ([u8; 32], [u8; 32]) {
        (self.genesis.core_hash.0, self.genesis.result.0)
    }

    /// Exact original signed header.
    #[must_use]
    pub fn header(&self) -> BlockHeader {
        self.header
    }

    /// Execution commitments of the pinned first decision.
    #[must_use]
    pub fn commitment(&self) -> &ExecutionResultCommitment {
        &self.commitment
    }
}
