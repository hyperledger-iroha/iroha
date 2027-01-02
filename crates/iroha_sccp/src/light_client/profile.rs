//! Compiled source-chain profiles of the running release (`specs/sccp.md` §4.13.2, §4.13.3).
//!
//! A profile holds everything about a source chain that is fixed by the chain itself rather than
//! by Taira governance: genesis identity, slot timing, the hard-fork schedule with its fork
//! versions, and `supported_until`, the last epoch or time the verifier supports. None of it is
//! stored in light-client `params`.
//!
//! **Versions.** Each network's profiles are append-only and numbered from 1: version `v` is
//! element `v − 1` of [`ETHEREUM_MAINNET_VERSIONS`], [`BSC_MAINNET_VERSIONS`],
//! [`TON_MAINNET_VERSIONS`], [`TON_TESTNET_VERSIONS`], [`SOLANA_TESTNET_VERSIONS`] or
//! [`ETHEREUM_SEPOLIA_VERSIONS`], and a release only ever appends a version, never edits one.
//! Version 1 ([`GENESIS_PROFILE_VERSION`]) is active from genesis. A later version (a
//! source-chain hard fork or a `supported_until` extension) becomes active only when the
//! root has selected its native verifier through a governed, validator-attested runtime
//! change set and Parliament enacts `ActivateLightClientProfile` with its
//! [`profile hash`](EthereumChainProfileV1::profile_hash); world state then records the version,
//! its hash and the Taira height it is active from. The genesis of a testnets foundation records
//! one fixed version of each network itself, active from the next block.
//!
//! **Sleeping versions.** A genesis can select verifiers beyond the version that it starts
//! under. They prove nothing until an `ActivateLightClientProfile` names them, and the active
//! version keeps working until its own end. Such a version repeats the rules of its predecessor
//! with a later `supported_until`, so activating it first takes a check that the source chain
//! still follows those rules.
//!
//! [`SccpLcActiveProfilesV1`] is the active version and hash of every network.
//! [`SccpLcActiveProfilesV1::policy_hash`] commits to it and is bound into every block's
//! confidential feature digest, so a release that only appends a version not yet activated keeps
//! the same digest. [`SccpLcProfileCatalogV1::resolve`] returns the compiled profiles of an
//! active selection, or [`SccpLcProfileUnavailableV1`] when the running release does not compile
//! an active version (or compiles other content under it); Taira then fails closed instead of
//! verifying under different rules.

use core::fmt;

use iroha_data_model::bridge::SccpNetworkV1;

use crate::{
    ethereum_native::{
        EthereumLightClientError, FINALITY_PARTICIPANT_THRESHOLD, ForkActivation, ForkSchedule,
        SLOTS_PER_EPOCH, SLOTS_PER_SYNC_COMMITTEE_PERIOD,
    },
    v1::{constants::SOLANA_TESTNET_GENESIS_HASH, hashes::keccak256},
};

/// Ethereum mainnet beacon genesis time (seconds).
pub const ETHEREUM_MAINNET_GENESIS_TIME_S: u64 = 1_606_824_023;
/// Ethereum slot duration (seconds).
pub const ETHEREUM_SECONDS_PER_SLOT: u64 = 12;
/// Ethereum mainnet genesis validators root.
pub const ETHEREUM_MAINNET_GENESIS_VALIDATORS_ROOT: [u8; 32] = [
    0x4b, 0x36, 0x3d, 0xb9, 0x4e, 0x28, 0x61, 0x20, 0xd7, 0x6e, 0xb9, 0x05, 0x34, 0x0f, 0xdd, 0x4e,
    0x54, 0xbf, 0xe9, 0xf0, 0x6b, 0xf3, 0x3f, 0xf6, 0xcf, 0x5a, 0xd2, 0x7f, 0x51, 0x1b, 0xfe, 0x95,
];
/// Ethereum mainnet Altair-through-Fulu activation epochs and fork versions.
pub const ETHEREUM_MAINNET_FORKS: [ForkActivation; 6] = [
    ForkActivation::new(74_240, [0x01, 0, 0, 0]),
    ForkActivation::new(144_896, [0x02, 0, 0, 0]),
    ForkActivation::new(194_048, [0x03, 0, 0, 0]),
    ForkActivation::new(269_568, [0x04, 0, 0, 0]),
    ForkActivation::new(364_032, [0x05, 0, 0, 0]),
    ForkActivation::new(411_392, [0x06, 0, 0, 0]),
];
/// Ethereum mainnet Gloas activation (2027-01-26T14:40:23Z). Version 1 does not know this fork
/// and refuses everything that is signed or finalized from then on.
pub const ETHEREUM_MAINNET_GLOAS: ForkActivation = ForkActivation::new(505_600, [0x07, 0, 0, 0]);
/// Last Ethereum mainnet epoch the compiled profile versions support (2027-06-30T00:00:00Z).
///
/// No fork after Gloas is compiled. A later release appends a profile version whose bound is the
/// epoch before the next scheduled fork (or its own support horizon while none is scheduled), and
/// the Parliament activates it; wallets stop burning seven days before the active bound (§7.2).
pub const ETHEREUM_MAINNET_SUPPORTED_UNTIL_EPOCH: u64 = 540_337;
/// Ethereum Sepolia beacon genesis time (seconds).
pub const ETHEREUM_SEPOLIA_GENESIS_TIME_S: u64 = 1_655_733_600;
/// Ethereum Sepolia genesis validators root.
pub const ETHEREUM_SEPOLIA_GENESIS_VALIDATORS_ROOT: [u8; 32] = [
    0xd8, 0xea, 0x17, 0x1f, 0x3c, 0x94, 0xae, 0xa2, 0x1e, 0xbc, 0x42, 0xa1, 0xed, 0x61, 0x05, 0x2a,
    0xcf, 0x3f, 0x92, 0x09, 0xc0, 0x0e, 0x4e, 0xfb, 0xaa, 0xdd, 0xac, 0x09, 0xed, 0x9b, 0x80, 0x78,
];
/// Ethereum Sepolia Altair-through-Fulu activation epochs and fork versions.
pub const ETHEREUM_SEPOLIA_FORKS: [ForkActivation; 6] = [
    ForkActivation::new(50, [0x90, 0, 0, 0x70]),
    ForkActivation::new(100, [0x90, 0, 0, 0x71]),
    ForkActivation::new(56_832, [0x90, 0, 0, 0x72]),
    ForkActivation::new(132_608, [0x90, 0, 0, 0x73]),
    ForkActivation::new(222_464, [0x90, 0, 0, 0x74]),
    ForkActivation::new(272_640, [0x90, 0, 0, 0x75]),
];
/// Ethereum Sepolia Gloas activation (2026-10-06T13:53:36Z).
pub const ETHEREUM_SEPOLIA_GLOAS: ForkActivation = ForkActivation::new(353_024, [0x90, 0, 0, 0x76]);
/// Last Ethereum Sepolia epoch profile version 1 supports (2027-06-30T00:00:00Z).
pub const ETHEREUM_SEPOLIA_SUPPORTED_UNTIL_EPOCH: u64 = 412_968;
/// Last Ethereum Sepolia epoch profile version 2 supports (2027-12-31T00:00:00Z).
pub const ETHEREUM_SEPOLIA_V2_SUPPORTED_UNTIL_EPOCH: u64 = 454_368;
/// EIP-2935 history storage contract.
pub const ETHEREUM_HISTORY_STORAGE_ADDRESS: [u8; 20] = [
    0x00, 0x00, 0xf9, 0x08, 0x27, 0xf1, 0xc5, 0x3a, 0x10, 0xcb, 0x7a, 0x02, 0x33, 0x5b, 0x17, 0x53,
    0x20, 0x00, 0x29, 0x35,
];
/// Keccak-256 of the EIP-2935 history storage contract code, the same on every network.
pub const ETHEREUM_HISTORY_STORAGE_CODE_HASH: [u8; 32] = [
    0x6e, 0x49, 0xe6, 0x67, 0x82, 0x03, 0x7c, 0x05, 0x55, 0x89, 0x78, 0x70, 0xe2, 0x9f, 0xa5, 0xe5,
    0x52, 0xda, 0xf4, 0x71, 0x95, 0x52, 0x13, 0x1a, 0x0a, 0xbc, 0xe7, 0x79, 0xda, 0xec, 0x0a, 0x5d,
];
/// EIP-2935 `HISTORY_SERVE_WINDOW`: `1 <= E - B <= 8191` for a `HistoryContract` proof.
pub const ETHEREUM_HISTORY_SERVE_WINDOW: u64 = 8_191;
/// Hard bound on `LightClientUpdate`s in one advance (§4.13.3).
pub const ETHEREUM_MAX_UPDATES_PER_ADVANCE: usize = 16;
/// Hard bound on parent-linked headers in one `HeaderChain` ancestry.
pub const ETHEREUM_MAX_ANCESTRY_HEADERS: usize = 256;
/// Hard bound on headers in one `Backfill` segment.
pub const ETHEREUM_MAX_BACKFILL_HEADERS: usize = 256;
/// Largest amount by which a source slot may lead the Taira block time.
pub const MAX_SOURCE_FUTURE_MS: u64 = 60_000;

/// Tag of the Gloas activation in the policy bytes. A profile that does not schedule Gloas
/// commits no such bytes, so the preimage of mainnet version 1 stays fixed.
const ETHEREUM_GLOAS_TAG: &[u8] = b"SCCP/LC/ETHEREUM/GLOAS/V1";

/// Compiled Ethereum chain profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EthereumChainProfileV1 {
    network: SccpNetworkV1,
    /// Beacon genesis time (seconds).
    pub genesis_time_s: u64,
    /// Slot duration (seconds).
    pub seconds_per_slot: u64,
    /// Genesis validators root bound into every signing domain.
    pub genesis_validators_root: [u8; 32],
    /// Altair-through-Fulu activations.
    pub forks: [ForkActivation; 6],
    /// Gloas activation; a version without it refuses Gloas evidence.
    pub gloas: Option<ForkActivation>,
    /// Last supported epoch; anything signed or finalized later fails closed.
    pub supported_until_epoch: u64,
    /// EIP-2935 history storage contract.
    pub history_storage_address: [u8; 20],
    /// Code hash of the history storage contract.
    pub history_storage_code_hash: [u8; 32],
    /// EIP-2935 ring size.
    pub history_serve_window: u64,
}

/// Ethereum mainnet profile version 1 (active from genesis).
pub const ETHEREUM_MAINNET: EthereumChainProfileV1 = EthereumChainProfileV1 {
    network: SccpNetworkV1::EthereumMainnet,
    genesis_time_s: ETHEREUM_MAINNET_GENESIS_TIME_S,
    seconds_per_slot: ETHEREUM_SECONDS_PER_SLOT,
    genesis_validators_root: ETHEREUM_MAINNET_GENESIS_VALIDATORS_ROOT,
    forks: ETHEREUM_MAINNET_FORKS,
    gloas: None,
    supported_until_epoch: ETHEREUM_MAINNET_SUPPORTED_UNTIL_EPOCH,
    history_storage_address: ETHEREUM_HISTORY_STORAGE_ADDRESS,
    history_storage_code_hash: ETHEREUM_HISTORY_STORAGE_CODE_HASH,
    history_serve_window: ETHEREUM_HISTORY_SERVE_WINDOW,
};

/// Ethereum mainnet profile version 2. Only the Gloas activation differs from version 1.
pub const ETHEREUM_MAINNET_V2: EthereumChainProfileV1 = EthereumChainProfileV1 {
    gloas: Some(ETHEREUM_MAINNET_GLOAS),
    ..ETHEREUM_MAINNET
};

/// Ethereum mainnet profile versions compiled into this release, append-only: version `v` is
/// element `v − 1`.
pub const ETHEREUM_MAINNET_VERSIONS: &[EthereumChainProfileV1] =
    &[ETHEREUM_MAINNET, ETHEREUM_MAINNET_V2];

/// Ethereum Sepolia profile version 1.
pub const ETHEREUM_SEPOLIA: EthereumChainProfileV1 = EthereumChainProfileV1 {
    network: SccpNetworkV1::EthereumSepolia,
    genesis_time_s: ETHEREUM_SEPOLIA_GENESIS_TIME_S,
    seconds_per_slot: ETHEREUM_SECONDS_PER_SLOT,
    genesis_validators_root: ETHEREUM_SEPOLIA_GENESIS_VALIDATORS_ROOT,
    forks: ETHEREUM_SEPOLIA_FORKS,
    gloas: Some(ETHEREUM_SEPOLIA_GLOAS),
    supported_until_epoch: ETHEREUM_SEPOLIA_SUPPORTED_UNTIL_EPOCH,
    history_storage_address: ETHEREUM_HISTORY_STORAGE_ADDRESS,
    history_storage_code_hash: ETHEREUM_HISTORY_STORAGE_CODE_HASH,
    history_serve_window: ETHEREUM_HISTORY_SERVE_WINDOW,
};

/// Ethereum Sepolia profile version 2. Only the end differs from version 1.
pub const ETHEREUM_SEPOLIA_V2: EthereumChainProfileV1 =
    ETHEREUM_SEPOLIA.with_supported_until_epoch(ETHEREUM_SEPOLIA_V2_SUPPORTED_UNTIL_EPOCH);

/// Ethereum Sepolia profile versions compiled into this release, append-only.
pub const ETHEREUM_SEPOLIA_VERSIONS: &[EthereumChainProfileV1] =
    &[ETHEREUM_SEPOLIA, ETHEREUM_SEPOLIA_V2];

impl EthereumChainProfileV1 {
    /// Ethereum network that this profile binds.
    #[must_use]
    pub const fn network(&self) -> SccpNetworkV1 {
        self.network
    }

    /// The validated fork schedule.
    ///
    /// # Errors
    ///
    /// Returns the schedule error of a malformed profile (never for a compiled version).
    pub fn schedule(&self) -> Result<ForkSchedule, EthereumLightClientError> {
        ForkSchedule::new(self.genesis_validators_root, self.forks, self.gloas)
    }

    /// The same profile with another `supported_until` epoch (a later profile version).
    #[must_use]
    pub const fn with_supported_until_epoch(mut self, epoch: u64) -> Self {
        self.supported_until_epoch = epoch;
        self
    }

    /// Unix time of the start of `slot` in milliseconds, or `None` on overflow.
    #[must_use]
    pub const fn slot_start_ms(&self, slot: u64) -> Option<u64> {
        let Some(offset) = slot.checked_mul(self.seconds_per_slot) else {
            return None;
        };
        let Some(seconds) = self.genesis_time_s.checked_add(offset) else {
            return None;
        };
        seconds.checked_mul(1_000)
    }

    /// The slot in progress at unix time `unix_ms` (slot 0 before genesis).
    #[must_use]
    pub const fn slot_at_ms(&self, unix_ms: u64) -> u64 {
        let seconds = unix_ms / 1_000;
        if seconds < self.genesis_time_s || self.seconds_per_slot == 0 {
            return 0;
        }
        (seconds - self.genesis_time_s) / self.seconds_per_slot
    }

    /// First slot of a sync-committee period, or `None` on overflow.
    #[must_use]
    pub const fn period_start_slot(period: u64) -> Option<u64> {
        period.checked_mul(SLOTS_PER_SYNC_COMMITTEE_PERIOD)
    }

    /// Unix time at which `period` starts, in milliseconds.
    #[must_use]
    pub const fn period_start_ms(&self, period: u64) -> Option<u64> {
        match Self::period_start_slot(period) {
            Some(slot) => self.slot_start_ms(slot),
            None => None,
        }
    }

    /// Unix time at which the committee of `period` is superseded (the next period starts).
    #[must_use]
    pub const fn period_end_ms(&self, period: u64) -> Option<u64> {
        match period.checked_add(1) {
            Some(next) => self.period_start_ms(next),
            None => None,
        }
    }

    /// Whether `slot` lies at or before the supported epoch bound.
    #[must_use]
    pub const fn supports_slot(&self, slot: u64) -> bool {
        slot / SLOTS_PER_EPOCH <= self.supported_until_epoch
    }

    /// Unix time (ms) of the first slot beyond `supported_until`: evidence signed from then on
    /// fails closed until the Parliament activates a profile version that extends the bound.
    /// Wallets stop burning seven days before it (§7.2).
    #[must_use]
    pub const fn supported_until_ms(&self) -> Option<u64> {
        match self.supported_until_epoch.checked_add(1) {
            Some(epoch) => match epoch.checked_mul(SLOTS_PER_EPOCH) {
                Some(slot) => self.slot_start_ms(slot),
                None => None,
            },
            None => None,
        }
    }

    /// Unix time at which the EIP-2935 history contract became active (the Electra/Prague
    /// activation), in milliseconds.
    #[must_use]
    pub const fn history_contract_active_from_ms(&self) -> Option<u64> {
        match self.forks[4].epoch().checked_mul(SLOTS_PER_EPOCH) {
            Some(slot) => self.slot_start_ms(slot),
            None => None,
        }
    }

    /// Canonical fixed-layout bytes committed by the policy hash, followed by the tagged Gloas
    /// activation when the profile schedules it. The genesis validators root names the network.
    #[must_use]
    pub fn policy_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(320);
        out.extend_from_slice(b"SCCP/LC/PROFILE/ETHEREUM/V1");
        out.extend_from_slice(&self.genesis_time_s.to_be_bytes());
        out.extend_from_slice(&self.seconds_per_slot.to_be_bytes());
        out.extend_from_slice(&self.genesis_validators_root);
        for activation in self.forks {
            out.extend_from_slice(&activation.epoch().to_be_bytes());
            out.extend_from_slice(&activation.version());
        }
        out.extend_from_slice(&self.supported_until_epoch.to_be_bytes());
        out.extend_from_slice(&self.history_storage_address);
        out.extend_from_slice(&self.history_storage_code_hash);
        out.extend_from_slice(&self.history_serve_window.to_be_bytes());
        for bound in [
            FINALITY_PARTICIPANT_THRESHOLD,
            ETHEREUM_MAX_UPDATES_PER_ADVANCE,
            ETHEREUM_MAX_ANCESTRY_HEADERS,
            ETHEREUM_MAX_BACKFILL_HEADERS,
        ] {
            out.extend_from_slice(&u64::try_from(bound).unwrap_or(u64::MAX).to_be_bytes());
        }
        out.extend_from_slice(&MAX_SOURCE_FUTURE_MS.to_be_bytes());
        if let Some(gloas) = self.gloas {
            out.extend_from_slice(ETHEREUM_GLOAS_TAG);
            out.extend_from_slice(&gloas.epoch().to_be_bytes());
            out.extend_from_slice(&gloas.version());
        }
        out
    }

    /// Keccak-256 of [`Self::policy_bytes`]: the hash an `ActivateLightClientProfile` names and
    /// world state records for this version (§4.13.2).
    #[must_use]
    pub fn profile_hash(&self) -> [u8; 32] {
        keccak256(&[&self.policy_bytes()])
    }
}

/// BNB Smart Chain mainnet EIP-155 chain id.
pub const BSC_MAINNET_CHAIN_ID: u64 = 56;
/// Parlia epoch length after Maxwell (blocks between validator-set checkpoints).
pub const BSC_EPOCH_LENGTH: u64 = 1_000;
/// Mainnet time (ms) at which Osaka and Mendel activate together: the first supported header
/// layout (21 fields, millisecond timestamps in the mix digest).
pub const BSC_MAINNET_SUPPORTED_FROM_MS: u64 = 1_777_343_400_000;
/// Last BSC mainnet time (ms) profile version 1 supports (2027-06-30T00:00:00Z).
///
/// The post-Mendel header, epoch and fast-finality rules also cover Pasteur, activated on
/// 2026-08-25 at 02:30 UTC. This was checked against BSC v1.7.7, commit
/// `2ded28fb832f4aa38078b56048ad22f74a737240`: its `params/config.go` fixes that date,
/// while `core/types/block.go` and `consensus/parlia` retain these light-client rules.
/// See <https://github.com/bnb-chain/bsc/releases/tag/v1.7.7> and BEP-673.
///
/// This bound is a support horizon, not a scheduled source-chain fork date. A later incompatible
/// fork requires an appended profile version and Parliament activation before its verified
/// activation time; wallets stop burning seven days before the active bound (§7.2).
pub const BSC_MAINNET_SUPPORTED_UNTIL_MS: u64 = 1_814_313_600_000;
/// Hard bound on steps in one BSC advance (§4.13.3).
pub const BSC_MAX_STEPS_PER_ADVANCE: usize = 16;
/// Hard bound on parent-linked headers in one BSC step, proof ancestry or backfill.
pub const BSC_MAX_SEGMENT_HEADERS: usize = 256;
/// Largest Parlia validator set (the vote bitmap is a `u64`).
pub const BSC_MAX_VALIDATORS: usize = 64;

/// Compiled BSC chain profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BscChainProfileV1 {
    /// EIP-155 chain id.
    pub chain_id: u64,
    /// Parlia epoch length.
    pub epoch_length: u64,
    /// First supported header time (ms); earlier headers fail closed.
    pub supported_from_ms: u64,
    /// Last supported header time (ms); later headers fail closed.
    pub supported_until_ms: u64,
}

/// BSC mainnet profile version 1 (active from genesis).
pub const BSC_MAINNET: BscChainProfileV1 = BscChainProfileV1 {
    chain_id: BSC_MAINNET_CHAIN_ID,
    epoch_length: BSC_EPOCH_LENGTH,
    supported_from_ms: BSC_MAINNET_SUPPORTED_FROM_MS,
    supported_until_ms: BSC_MAINNET_SUPPORTED_UNTIL_MS,
};

/// BSC mainnet profile versions compiled into this release, append-only: version `v` is element
/// `v − 1`.
pub const BSC_MAINNET_VERSIONS: &[BscChainProfileV1] = &[BSC_MAINNET];

impl BscChainProfileV1 {
    /// The same profile with another `supported_until` time (a later profile version).
    #[must_use]
    pub const fn with_supported_until_ms(mut self, until_ms: u64) -> Self {
        self.supported_until_ms = until_ms;
        self
    }

    /// The same profile with another first supported time (synthetic test chains).
    #[must_use]
    pub const fn with_supported_from_ms(mut self, from_ms: u64) -> Self {
        self.supported_from_ms = from_ms;
        self
    }

    /// Whether a header timestamped `time_ms` lies in the supported fork window.
    #[must_use]
    pub const fn supports_time(&self, time_ms: u64) -> bool {
        self.supported_from_ms <= time_ms && time_ms <= self.supported_until_ms
    }

    /// Whether `height` is an epoch checkpoint.
    #[must_use]
    pub const fn is_epoch_checkpoint(&self, height: u64) -> bool {
        self.epoch_length != 0 && height.is_multiple_of(self.epoch_length)
    }

    /// Canonical fixed-layout bytes committed by the policy hash.
    #[must_use]
    pub fn policy_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(96);
        out.extend_from_slice(b"SCCP/LC/PROFILE/BSC/V1");
        for value in [
            self.chain_id,
            self.epoch_length,
            self.supported_from_ms,
            self.supported_until_ms,
        ] {
            out.extend_from_slice(&value.to_be_bytes());
        }
        for bound in [
            BSC_MAX_STEPS_PER_ADVANCE,
            BSC_MAX_SEGMENT_HEADERS,
            BSC_MAX_VALIDATORS,
        ] {
            out.extend_from_slice(&u64::try_from(bound).unwrap_or(u64::MAX).to_be_bytes());
        }
        out.extend_from_slice(&MAX_SOURCE_FUTURE_MS.to_be_bytes());
        out
    }

    /// Keccak-256 of [`Self::policy_bytes`]: the hash an `ActivateLightClientProfile` names and
    /// world state records for this version (§4.13.2).
    #[must_use]
    pub fn profile_hash(&self) -> [u8; 32] {
        keccak256(&[&self.policy_bytes()])
    }
}

/// Margin subtracted from a TON epoch's `utime_until + stake_held_for` (ms): one hour.
pub const TON_FRESHNESS_MARGIN_MS: u64 = 3_600_000;
/// TON testnet V2 extension committed by Taira Parliament at height 18,071.
pub const TON_TESTNET_FRESHNESS_EXTENSION_MS: u64 = 604_800_000;
/// Only the V2 profile commits these additional bytes. V1 preimages stay fixed.
const TON_FRESHNESS_EXTENSION_TAG: &[u8] = b"SCCP/LC/TON/EXTENSION/V1";
/// Last TON mainnet time (ms) profile version 1 supports (2027-06-30T00:00:00Z).
pub const TON_MAINNET_SUPPORTED_UNTIL_MS: u64 = 1_814_313_600_000;
/// Hard bound on key-block hops in one TON advance.
pub const TON_MAX_HOPS_PER_ADVANCE: usize = 16;
/// Hard bound on shard blocks walked in one TON proof.
pub const TON_MAX_SHARD_LINKS: usize = 32;

/// Compiled TON chain profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TonChainProfileV1 {
    network: SccpNetworkV1,
    /// Masterchain zerostate root hash from the official TON global configuration.
    pub zerostate_root_hash: [u8; 32],
    /// Masterchain zerostate file hash from the official TON global configuration.
    pub zerostate_file_hash: [u8; 32],
    /// Margin subtracted from an epoch's end of stake lock (ms).
    pub freshness_margin_ms: u64,
    /// Extension committed by the selected testnet verifier. Zero for V1.
    freshness_extension_ms: u64,
    /// Last supported block time (ms); later blocks fail closed.
    pub supported_until_ms: u64,
}

/// TON mainnet profile version 1, active from genesis (global id −239 and the TL-B layouts are
/// interpreted by `ton_native`). Zerostate hashes come from <https://ton.org/global-config.json>.
pub const TON_MAINNET: TonChainProfileV1 = TonChainProfileV1 {
    network: SccpNetworkV1::TonMainnet,
    zerostate_root_hash: [
        0x17, 0xa3, 0xa9, 0x29, 0x92, 0xaa, 0xbe, 0xa7, 0x85, 0xa7, 0xa0, 0x90, 0x98, 0x5a, 0x26,
        0x5c, 0xd3, 0x1f, 0x32, 0x3d, 0x84, 0x9d, 0xa5, 0x12, 0x39, 0x73, 0x7e, 0x32, 0x1f, 0xb0,
        0x55, 0x69,
    ],
    zerostate_file_hash: [
        0x5e, 0x99, 0x4f, 0xcf, 0x4d, 0x42, 0x5c, 0x0a, 0x6c, 0xe6, 0xa7, 0x92, 0x59, 0x4b, 0x71,
        0x73, 0x20, 0x5f, 0x74, 0x0a, 0x39, 0xcd, 0x56, 0xf5, 0x37, 0xde, 0xfd, 0x28, 0xb4, 0x8a,
        0x0f, 0x6e,
    ],
    freshness_margin_ms: TON_FRESHNESS_MARGIN_MS,
    freshness_extension_ms: 0,
    supported_until_ms: TON_MAINNET_SUPPORTED_UNTIL_MS,
};

/// TON mainnet profile versions compiled into this release, append-only: version `v` is element
/// `v − 1`.
pub const TON_MAINNET_VERSIONS: &[TonChainProfileV1] = &[TON_MAINNET];

/// TON testnet version 1. Zerostate hashes are pinned from
/// <https://ton.org/testnet-global.config.json>. Parliament selects the fresh key-block bootstrap.
pub const TON_TESTNET: TonChainProfileV1 = TonChainProfileV1 {
    network: SccpNetworkV1::TonTestnet,
    zerostate_root_hash: [
        0x82, 0x3f, 0x81, 0xf3, 0x06, 0xff, 0x02, 0x69, 0x4f, 0x93, 0x5c, 0xf5, 0x02, 0x15, 0x48,
        0xe3, 0xce, 0x2b, 0x86, 0xb5, 0x29, 0x81, 0x2a, 0xf6, 0xa1, 0x21, 0x48, 0x87, 0x9e, 0x95,
        0xa1, 0x28,
    ],
    zerostate_file_hash: [
        0x67, 0xe2, 0x0a, 0xc1, 0x84, 0xb9, 0xe0, 0x39, 0xa6, 0x26, 0x67, 0xac, 0xc3, 0xf9, 0xc0,
        0x0f, 0x90, 0xf3, 0x59, 0xa7, 0x67, 0x38, 0x23, 0x33, 0x79, 0xef, 0xa4, 0x76, 0x04, 0x98,
        0x0c, 0xe8,
    ],
    freshness_margin_ms: TON_FRESHNESS_MARGIN_MS,
    freshness_extension_ms: 0,
    supported_until_ms: 1_814_313_600_000,
};
/// TON testnet V2. Only the extension differs from the original profile.
pub const TON_TESTNET_V2: TonChainProfileV1 = TonChainProfileV1 {
    freshness_extension_ms: TON_TESTNET_FRESHNESS_EXTENSION_MS,
    ..TON_TESTNET
};
/// TON testnet V3. Only the end differs from V2 (2027-12-31T00:00:00Z).
pub const TON_TESTNET_V3: TonChainProfileV1 =
    TON_TESTNET_V2.with_supported_until_ms(1_830_211_200_000);
/// Compiled TON testnet versions in activation order.
pub const TON_TESTNET_VERSIONS: &[TonChainProfileV1] =
    &[TON_TESTNET, TON_TESTNET_V2, TON_TESTNET_V3];

impl TonChainProfileV1 {
    /// TON network whose global ID, zerostate and signing sets this profile binds.
    #[must_use]
    pub const fn network(&self) -> SccpNetworkV1 {
        self.network
    }

    /// The same profile with another `supported_until` time.
    #[must_use]
    pub const fn with_supported_until_ms(mut self, until_ms: u64) -> Self {
        self.supported_until_ms = until_ms;
        self
    }

    /// Taira time (ms) from which an epoch valid until `valid_until` (s) whose stake is held
    /// for `stake_held_for` (s) is stale: `(valid_until + stake_held_for) · 1000 −
    /// freshness_margin_ms + freshness_extension_ms`. Every TON consumer (signature checks,
    /// bootstrap, usability, wallets, keepers) uses this one rule.
    #[must_use]
    pub fn stale_from_ms(&self, valid_until: u32, stake_held_for: u32) -> u64 {
        (u64::from(valid_until) + u64::from(stake_held_for))
            .saturating_mul(1000)
            .saturating_sub(self.freshness_margin_ms)
            .saturating_add(self.freshness_extension_ms)
    }

    /// How long (ms) an epoch holding stake for `stake_held_for` (s) stays fresh after its own
    /// `valid_until`: `stake_held_for · 1000 + freshness_extension_ms − freshness_margin_ms`, or
    /// `None` when that is not positive. Such an epoch is stale no later than the moment the
    /// next key block can exist, so a light client could never advance past it.
    #[must_use]
    pub fn freshness_after_round_ms(&self, stake_held_for: u32) -> Option<u64> {
        (u64::from(stake_held_for) * 1000)
            .saturating_add(self.freshness_extension_ms)
            .checked_sub(self.freshness_margin_ms)
            .filter(|window| *window > 0)
    }

    /// The immutable V1 profile bytes followed by the tagged extension for V2.
    #[must_use]
    pub fn policy_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(162);
        out.extend_from_slice(b"SCCP/LC/PROFILE/TON/V1");
        out.extend_from_slice(
            &self
                .network
                .ton_global_id()
                .expect("compiled TON profile")
                .to_be_bytes(),
        );
        out.extend_from_slice(&self.zerostate_root_hash);
        out.extend_from_slice(&self.zerostate_file_hash);
        for value in [self.freshness_margin_ms, self.supported_until_ms] {
            out.extend_from_slice(&value.to_be_bytes());
        }
        for bound in [TON_MAX_HOPS_PER_ADVANCE, TON_MAX_SHARD_LINKS] {
            out.extend_from_slice(&u64::try_from(bound).unwrap_or(u64::MAX).to_be_bytes());
        }
        out.extend_from_slice(&MAX_SOURCE_FUTURE_MS.to_be_bytes());
        if self.freshness_extension_ms != 0 {
            out.extend_from_slice(TON_FRESHNESS_EXTENSION_TAG);
            out.extend_from_slice(&self.freshness_extension_ms.to_be_bytes());
        }
        out
    }

    /// Keccak-256 of [`Self::policy_bytes`]: the hash an `ActivateLightClientProfile` names and
    /// world state records for this version (§4.13.2).
    #[must_use]
    pub fn profile_hash(&self) -> [u8; 32] {
        keccak256(&[&self.policy_bytes()])
    }
}

/// Most parent links from a certified Solana block down to an older one.
pub const SOLANA_MAX_PARENT_LINKS: usize = 32;
/// Most validators in a Solana set: Solana admits no more vote accounts to an epoch.
pub const SOLANA_MAX_VALIDATORS: usize = 2_000;
/// Most signers with an unrecorded key in one Solana certificate. The work of a transaction bounds
/// them further.
pub const SOLANA_MAX_EXTRA_SIGNERS: usize = 512;

/// Compiled profile of a Solana cluster (`specs/sccp_solana.md` §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaChainProfileV1 {
    network: SccpNetworkV1,
    /// Hash of the cluster's genesis configuration.
    pub genesis_hash: [u8; 32],
    /// First epoch of regular length. Earlier slots are not supported.
    pub first_normal_epoch: u64,
    /// First slot of that epoch.
    pub first_normal_slot: u64,
    /// Slots of a regular epoch.
    pub slots_per_epoch: u64,
    /// Last supported block time (ms); later blocks fail closed. Proofs rest on Solana's rule that a block
    /// holds no transaction with an invalid nonce, so this ends before any release that changes
    /// the rule.
    pub supported_until_ms: u64,
}

/// Solana testnet version 1. The schedule is the cluster's `EpochSchedule` sysvar.
pub const SOLANA_TESTNET: SolanaChainProfileV1 = SolanaChainProfileV1 {
    network: SccpNetworkV1::SolanaTestnet,
    genesis_hash: SOLANA_TESTNET_GENESIS_HASH,
    first_normal_epoch: 14,
    first_normal_slot: 524_256,
    slots_per_epoch: 432_000,
    // 2027-03-30T00:00:00Z
    supported_until_ms: 1_806_364_800_000,
};

/// Solana testnet version 2. Like each later version it ends 90 days after its predecessor and
/// is activated only after the check of `specs/sccp_solana.md` §5.3 (2027-06-28T00:00:00Z).
pub const SOLANA_TESTNET_V2: SolanaChainProfileV1 =
    SOLANA_TESTNET.with_supported_until_ms(1_814_140_800_000);
/// Solana testnet version 3 (2027-09-26T00:00:00Z).
pub const SOLANA_TESTNET_V3: SolanaChainProfileV1 =
    SOLANA_TESTNET.with_supported_until_ms(1_821_916_800_000);
/// Solana testnet version 4 (2027-12-25T00:00:00Z).
pub const SOLANA_TESTNET_V4: SolanaChainProfileV1 =
    SOLANA_TESTNET.with_supported_until_ms(1_829_692_800_000);

/// Compiled Solana testnet versions in activation order.
pub const SOLANA_TESTNET_VERSIONS: &[SolanaChainProfileV1] = &[
    SOLANA_TESTNET,
    SOLANA_TESTNET_V2,
    SOLANA_TESTNET_V3,
    SOLANA_TESTNET_V4,
];

impl SolanaChainProfileV1 {
    /// Solana cluster that this profile binds.
    #[must_use]
    pub const fn network(&self) -> SccpNetworkV1 {
        self.network
    }

    /// The same profile with another `supported_until` time.
    #[must_use]
    pub const fn with_supported_until_ms(mut self, until_ms: u64) -> Self {
        self.supported_until_ms = until_ms;
        self
    }

    /// The same profile with another epoch schedule, for local clusters of tests.
    #[cfg(any(test, feature = "test-fixtures"))]
    #[must_use]
    pub const fn with_schedule(
        mut self,
        first_normal_epoch: u64,
        first_normal_slot: u64,
        slots_per_epoch: u64,
    ) -> Self {
        self.first_normal_epoch = first_normal_epoch;
        self.first_normal_slot = first_normal_slot;
        self.slots_per_epoch = slots_per_epoch;
        self
    }

    /// Epoch of `slot`, or `None` before the first regular epoch.
    #[must_use]
    pub const fn epoch_of(&self, slot: u64) -> Option<u64> {
        let Some(offset) = slot.checked_sub(self.first_normal_slot) else {
            return None;
        };
        let Some(epochs) = offset.checked_div(self.slots_per_epoch) else {
            return None;
        };
        self.first_normal_epoch.checked_add(epochs)
    }

    /// First slot of `epoch`, or `None` before the first regular epoch.
    #[must_use]
    pub fn first_slot(&self, epoch: u64) -> Option<u64> {
        epoch
            .checked_sub(self.first_normal_epoch)?
            .checked_mul(self.slots_per_epoch)?
            .checked_add(self.first_normal_slot)
    }

    /// The bytes that [`Self::profile_hash`] commits.
    #[must_use]
    pub fn policy_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(128);
        out.extend_from_slice(b"SCCP/LC/PROFILE/SOLANA/V1");
        out.extend_from_slice(&self.genesis_hash);
        for value in [
            self.first_normal_epoch,
            self.first_normal_slot,
            self.slots_per_epoch,
            self.supported_until_ms,
        ] {
            out.extend_from_slice(&value.to_be_bytes());
        }
        for bound in [
            SOLANA_MAX_PARENT_LINKS,
            SOLANA_MAX_VALIDATORS,
            SOLANA_MAX_EXTRA_SIGNERS,
        ] {
            out.extend_from_slice(&u64::try_from(bound).unwrap_or(u64::MAX).to_be_bytes());
        }
        out.extend_from_slice(&MAX_SOURCE_FUTURE_MS.to_be_bytes());
        out
    }

    /// Keccak-256 of [`Self::policy_bytes`]: the hash an `ActivateLightClientProfile` names and
    /// world state records for this version (§4.13.2).
    #[must_use]
    pub fn profile_hash(&self) -> [u8; 32] {
        keccak256(&[&self.policy_bytes()])
    }
}

/// One profile per source chain: the profiles a verifier call runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SccpChainProfilesV1 {
    /// Ethereum mainnet.
    pub ethereum: EthereumChainProfileV1,
    /// BSC mainnet.
    pub bsc: BscChainProfileV1,
    /// TON mainnet.
    pub ton: TonChainProfileV1,
    /// TON testnet.
    pub ton_testnet: TonChainProfileV1,
    /// Solana testnet.
    pub solana_testnet: SolanaChainProfileV1,
    /// Ethereum Sepolia.
    pub ethereum_sepolia: EthereumChainProfileV1,
}

/// Version 1 of every network: the profiles active from genesis.
pub const GENESIS_PROFILES: SccpChainProfilesV1 = SccpChainProfilesV1 {
    ethereum: ETHEREUM_MAINNET_VERSIONS[0],
    bsc: BSC_MAINNET_VERSIONS[0],
    ton: TON_MAINNET_VERSIONS[0],
    ton_testnet: TON_TESTNET_VERSIONS[0],
    solana_testnet: SOLANA_TESTNET_VERSIONS[0],
    ethereum_sepolia: ETHEREUM_SEPOLIA_VERSIONS[0],
};

/// The newest compiled version of every network.
pub const LATEST_PROFILES: SccpChainProfilesV1 = SccpChainProfilesV1 {
    ethereum: ETHEREUM_MAINNET_VERSIONS[ETHEREUM_MAINNET_VERSIONS.len() - 1],
    bsc: BSC_MAINNET_VERSIONS[BSC_MAINNET_VERSIONS.len() - 1],
    ton: TON_MAINNET_VERSIONS[TON_MAINNET_VERSIONS.len() - 1],
    ton_testnet: TON_TESTNET_VERSIONS[TON_TESTNET_VERSIONS.len() - 1],
    solana_testnet: SOLANA_TESTNET_VERSIONS[SOLANA_TESTNET_VERSIONS.len() - 1],
    ethereum_sepolia: ETHEREUM_SEPOLIA_VERSIONS[ETHEREUM_SEPOLIA_VERSIONS.len() - 1],
};

impl SccpChainProfilesV1 {
    /// Resolve the Ethereum verifier profile for a selected SCCP network.
    #[must_use]
    pub fn ethereum_for(&self, network: SccpNetworkV1) -> Option<&EthereumChainProfileV1> {
        let profile = match network {
            SccpNetworkV1::EthereumMainnet => &self.ethereum,
            SccpNetworkV1::EthereumSepolia => &self.ethereum_sepolia,
            _ => return None,
        };
        (profile.network() == network).then_some(profile)
    }

    /// Resolve the TON verifier profile for a selected SCCP network.
    #[must_use]
    pub fn ton_for(&self, network: SccpNetworkV1) -> Option<&TonChainProfileV1> {
        let profile = match network {
            SccpNetworkV1::TonMainnet => &self.ton,
            SccpNetworkV1::TonTestnet => &self.ton_testnet,
            _ => return None,
        };
        (profile.network() == network).then_some(profile)
    }

    /// Version 1 of every network ([`GENESIS_PROFILES`]).
    #[must_use]
    pub const fn genesis() -> &'static Self {
        &GENESIS_PROFILES
    }

    /// The newest compiled version of every network ([`LATEST_PROFILES`]). Off-chain tools
    /// (builders, wallets) use it; Taira execution resolves the versions active in world state
    /// instead ([`SccpLcProfileCatalogV1::resolve`]).
    #[must_use]
    pub const fn latest() -> &'static Self {
        &LATEST_PROFILES
    }

    /// Unix time (ms) from which source evidence of `network` lies beyond its profile's
    /// `supported_until` (`None` for Taira or on overflow).
    #[must_use]
    pub const fn supported_until_ms(&self, network: SccpNetworkV1) -> Option<u64> {
        match network {
            SccpNetworkV1::EthereumMainnet => self.ethereum.supported_until_ms(),
            SccpNetworkV1::EthereumSepolia => self.ethereum_sepolia.supported_until_ms(),
            SccpNetworkV1::BscMainnet => self.bsc.supported_until_ms.checked_add(1),
            SccpNetworkV1::TonMainnet => self.ton.supported_until_ms.checked_add(1),
            SccpNetworkV1::TonTestnet => self.ton_testnet.supported_until_ms.checked_add(1),
            SccpNetworkV1::SolanaTestnet => self.solana_testnet.supported_until_ms.checked_add(1),
            SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => None,
        }
    }

    /// The same profiles with another Ethereum profile.
    #[must_use]
    pub const fn with_ethereum(mut self, ethereum: EthereumChainProfileV1) -> Self {
        match ethereum.network {
            SccpNetworkV1::EthereumMainnet => self.ethereum = ethereum,
            SccpNetworkV1::EthereumSepolia => self.ethereum_sepolia = ethereum,
            _ => panic!("expected Ethereum profile"),
        }
        self
    }

    /// The same profiles with another BSC profile.
    #[must_use]
    pub const fn with_bsc(mut self, bsc: BscChainProfileV1) -> Self {
        self.bsc = bsc;
        self
    }

    /// The same profiles with another TON profile.
    #[must_use]
    pub const fn with_ton(mut self, ton: TonChainProfileV1) -> Self {
        match ton.network {
            SccpNetworkV1::TonMainnet => self.ton = ton,
            SccpNetworkV1::TonTestnet => self.ton_testnet = ton,
            _ => panic!("expected TON profile"),
        }
        self
    }

    /// The same profiles with another Solana profile.
    #[must_use]
    pub const fn with_solana(mut self, solana: SolanaChainProfileV1) -> Self {
        self.solana_testnet = solana;
        self
    }
}

/// Version of every network's profile before any activation.
pub const GENESIS_PROFILE_VERSION: u32 =
    iroha_data_model::sccp::light_client::SCCP_LC_GENESIS_PROFILE_VERSION_V1;

/// The compiled profile versions of every network, append-only: version `v` of a network is
/// element `v − 1` of its slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SccpLcProfileCatalogV1<'a> {
    /// Ethereum mainnet versions.
    pub ethereum: &'a [EthereumChainProfileV1],
    /// BSC mainnet versions.
    pub bsc: &'a [BscChainProfileV1],
    /// TON mainnet versions.
    pub ton: &'a [TonChainProfileV1],
    /// TON testnet versions.
    pub ton_testnet: &'a [TonChainProfileV1],
    /// Solana testnet versions.
    pub solana_testnet: &'a [SolanaChainProfileV1],
    /// Ethereum Sepolia versions.
    pub ethereum_sepolia: &'a [EthereumChainProfileV1],
}

/// The profile versions compiled into this release.
pub const COMPILED_CATALOG: SccpLcProfileCatalogV1<'static> = SccpLcProfileCatalogV1 {
    ethereum: ETHEREUM_MAINNET_VERSIONS,
    bsc: BSC_MAINNET_VERSIONS,
    ton: TON_MAINNET_VERSIONS,
    ton_testnet: TON_TESTNET_VERSIONS,
    solana_testnet: SOLANA_TESTNET_VERSIONS,
    ethereum_sepolia: ETHEREUM_SEPOLIA_VERSIONS,
};

/// Element `version − 1` of `versions` (`None` for version 0 or an uncompiled version).
fn at_version<T: Copy>(versions: &[T], version: u32) -> Option<T> {
    let index = usize::try_from(version.checked_sub(1)?).ok()?;
    versions.get(index).copied()
}

/// Number of compiled versions as a version number (saturating; catalogs are tiny).
fn newest(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

impl SccpLcProfileCatalogV1<'_> {
    /// The profile versions compiled into this release ([`COMPILED_CATALOG`]).
    #[must_use]
    pub const fn compiled() -> SccpLcProfileCatalogV1<'static> {
        COMPILED_CATALOG
    }

    /// The newest compiled version of `network`, or 0 for a network with no profile (Taira).
    #[must_use]
    pub fn latest_version(&self, network: SccpNetworkV1) -> u32 {
        match network {
            SccpNetworkV1::EthereumMainnet => newest(self.ethereum.len()),
            SccpNetworkV1::BscMainnet => newest(self.bsc.len()),
            SccpNetworkV1::TonMainnet => newest(self.ton.len()),
            SccpNetworkV1::TonTestnet => newest(self.ton_testnet.len()),
            SccpNetworkV1::SolanaTestnet => newest(self.solana_testnet.len()),
            SccpNetworkV1::EthereumSepolia => newest(self.ethereum_sepolia.len()),
            SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => 0,
        }
    }

    /// Profile hash of compiled version `version` of `network`, or `None` when this catalog does
    /// not compile it.
    #[must_use]
    pub fn profile_hash(&self, network: SccpNetworkV1, version: u32) -> Option<[u8; 32]> {
        match network {
            SccpNetworkV1::EthereumMainnet => {
                at_version(self.ethereum, version).map(|profile| profile.profile_hash())
            }
            SccpNetworkV1::BscMainnet => {
                at_version(self.bsc, version).map(|profile| profile.profile_hash())
            }
            SccpNetworkV1::TonMainnet => {
                at_version(self.ton, version).map(|profile| profile.profile_hash())
            }
            SccpNetworkV1::TonTestnet => {
                at_version(self.ton_testnet, version).map(|profile| profile.profile_hash())
            }
            SccpNetworkV1::SolanaTestnet => {
                at_version(self.solana_testnet, version).map(|profile| profile.profile_hash())
            }
            SccpNetworkV1::EthereumSepolia => {
                at_version(self.ethereum_sepolia, version).map(|profile| profile.profile_hash())
            }
            SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => None,
        }
    }

    /// Version 1 of every network with its hash: the active selection of a state that records
    /// no activation. A catalog without version 1 of a network yields a zero hash, which
    /// [`Self::resolve`] refuses.
    #[must_use]
    pub fn genesis(&self) -> SccpLcActiveProfilesV1 {
        let genesis = |network| SccpLcProfileRefV1 {
            version: GENESIS_PROFILE_VERSION,
            profile_hash: self
                .profile_hash(network, GENESIS_PROFILE_VERSION)
                .unwrap_or([0; 32]),
        };
        SccpLcActiveProfilesV1 {
            ethereum: genesis(SccpNetworkV1::EthereumMainnet),
            bsc: genesis(SccpNetworkV1::BscMainnet),
            ton: genesis(SccpNetworkV1::TonMainnet),
            ton_testnet: genesis(SccpNetworkV1::TonTestnet),
            solana_testnet: genesis(SccpNetworkV1::SolanaTestnet),
            ethereum_sepolia: genesis(SccpNetworkV1::EthereumSepolia),
        }
    }

    /// Check that this catalog compiles `profile` of `network` with exactly its hash.
    ///
    /// # Errors
    ///
    /// Returns [`SccpLcProfileUnavailableV1::NotCompiled`] or
    /// [`SccpLcProfileUnavailableV1::HashMismatch`].
    pub fn check(
        &self,
        network: SccpNetworkV1,
        profile: SccpLcProfileRefV1,
    ) -> Result<(), SccpLcProfileUnavailableV1> {
        let version = profile.version;
        match self.profile_hash(network, version) {
            None => Err(SccpLcProfileUnavailableV1::NotCompiled { network, version }),
            Some(hash) if hash != profile.profile_hash => {
                Err(SccpLcProfileUnavailableV1::HashMismatch { network, version })
            }
            Some(_) => Ok(()),
        }
    }

    /// The compiled profiles of an active selection.
    ///
    /// # Errors
    ///
    /// Returns the first network, in network order, whose active version this catalog does not
    /// compile or compiles with another hash. Taira fails closed on it (§4.13.2).
    pub fn resolve(
        &self,
        active: &SccpLcActiveProfilesV1,
    ) -> Result<SccpChainProfilesV1, SccpLcProfileUnavailableV1> {
        fn pick<T: Copy>(
            versions: &[T],
            network: SccpNetworkV1,
            profile: SccpLcProfileRefV1,
            hash: fn(&T) -> [u8; 32],
        ) -> Result<T, SccpLcProfileUnavailableV1> {
            let version = profile.version;
            let compiled = at_version(versions, version)
                .ok_or(SccpLcProfileUnavailableV1::NotCompiled { network, version })?;
            if hash(&compiled) == profile.profile_hash {
                Ok(compiled)
            } else {
                Err(SccpLcProfileUnavailableV1::HashMismatch { network, version })
            }
        }
        Ok(SccpChainProfilesV1 {
            ethereum: pick(
                self.ethereum,
                SccpNetworkV1::EthereumMainnet,
                active.ethereum,
                EthereumChainProfileV1::profile_hash,
            )?,
            bsc: pick(
                self.bsc,
                SccpNetworkV1::BscMainnet,
                active.bsc,
                BscChainProfileV1::profile_hash,
            )?,
            ton: pick(
                self.ton,
                SccpNetworkV1::TonMainnet,
                active.ton,
                TonChainProfileV1::profile_hash,
            )?,
            ton_testnet: pick(
                self.ton_testnet,
                SccpNetworkV1::TonTestnet,
                active.ton_testnet,
                TonChainProfileV1::profile_hash,
            )?,
            solana_testnet: pick(
                self.solana_testnet,
                SccpNetworkV1::SolanaTestnet,
                active.solana_testnet,
                SolanaChainProfileV1::profile_hash,
            )?,
            ethereum_sepolia: pick(
                self.ethereum_sepolia,
                SccpNetworkV1::EthereumSepolia,
                active.ethereum_sepolia,
                EthereumChainProfileV1::profile_hash,
            )?,
        })
    }
}

/// The external networks that carry a light-client profile, in the order the active-profile
/// hash commits them.
pub const SCCP_LC_PROFILE_NETWORKS_V1: [SccpNetworkV1; 6] = [
    SccpNetworkV1::EthereumMainnet,
    SccpNetworkV1::BscMainnet,
    SccpNetworkV1::TonMainnet,
    SccpNetworkV1::TonTestnet,
    SccpNetworkV1::SolanaTestnet,
    SccpNetworkV1::EthereumSepolia,
];

/// The networks whose version one belongs to the foundation of every Taira network. A chain
/// that a later release adds is absent here: a network that was founded before it must keep
/// its policy hash, its pruning schedule and its block quotas when it runs that release.
pub const SCCP_LC_BASELINE_NETWORKS_V1: [SccpNetworkV1; 4] = [
    SccpNetworkV1::EthereumMainnet,
    SccpNetworkV1::BscMainnet,
    SccpNetworkV1::TonMainnet,
    SccpNetworkV1::TonTestnet,
];

/// Whether version one of `network` belongs to the foundation of every Taira network.
#[must_use]
pub fn is_baseline_network(network: SccpNetworkV1) -> bool {
    SCCP_LC_BASELINE_NETWORKS_V1.contains(&network)
}

/// One network's active profile: its version and the hash world state recorded for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SccpLcProfileRefV1 {
    /// Profile version.
    pub version: u32,
    /// Keccak-256 of the version's policy bytes.
    pub profile_hash: [u8; 32],
}

/// The active profile of every network at one Taira height (§4.13.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SccpLcActiveProfilesV1 {
    /// Ethereum mainnet.
    pub ethereum: SccpLcProfileRefV1,
    /// BSC mainnet.
    pub bsc: SccpLcProfileRefV1,
    /// TON mainnet.
    pub ton: SccpLcProfileRefV1,
    /// TON testnet.
    pub ton_testnet: SccpLcProfileRefV1,
    /// Solana testnet.
    pub solana_testnet: SccpLcProfileRefV1,
    /// Ethereum Sepolia.
    pub ethereum_sepolia: SccpLcProfileRefV1,
}

impl SccpLcActiveProfilesV1 {
    /// The active profile of `network` (`None` for Taira, which has none).
    #[must_use]
    pub const fn get(&self, network: SccpNetworkV1) -> Option<SccpLcProfileRefV1> {
        match network {
            SccpNetworkV1::EthereumMainnet => Some(self.ethereum),
            SccpNetworkV1::BscMainnet => Some(self.bsc),
            SccpNetworkV1::TonMainnet => Some(self.ton),
            SccpNetworkV1::TonTestnet => Some(self.ton_testnet),
            SccpNetworkV1::SolanaTestnet => Some(self.solana_testnet),
            SccpNetworkV1::EthereumSepolia => Some(self.ethereum_sepolia),
            SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => None,
        }
    }

    /// The same selection with `profile` active for `network` (Taira is left unchanged).
    #[must_use]
    pub const fn with(mut self, network: SccpNetworkV1, profile: SccpLcProfileRefV1) -> Self {
        match network {
            SccpNetworkV1::EthereumMainnet => self.ethereum = profile,
            SccpNetworkV1::BscMainnet => self.bsc = profile,
            SccpNetworkV1::TonMainnet => self.ton = profile,
            SccpNetworkV1::TonTestnet => self.ton_testnet = profile,
            SccpNetworkV1::SolanaTestnet => self.solana_testnet = profile,
            SccpNetworkV1::EthereumSepolia => self.ethereum_sepolia = profile,
            SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => {}
        }
        self
    }

    /// Keccak-256 commitment to the active version and profile hash of every baseline network,
    /// in network order: the SCCP light-client input of the confidential feature digest.
    ///
    /// It depends only on the selection, so compiling a version that is not active leaves it
    /// unchanged. A chain that a later release adds enters with its domain once a network has
    /// activated another version of it. Its version one is active in every release that
    /// compiles it, also on networks founded before, so it cannot change their digest. The
    /// verifier that the signed genesis selects binds the hash of that version instead.
    #[must_use]
    pub fn policy_hash(&self) -> [u8; 32] {
        let mut bytes = Vec::with_capacity(SCCP_LC_PROFILE_NETWORKS_V1.len() * 36);
        for network in SCCP_LC_PROFILE_NETWORKS_V1 {
            let Some(profile) = self.get(network) else {
                continue;
            };
            if !is_baseline_network(network) {
                if profile.version == GENESIS_PROFILE_VERSION {
                    continue;
                }
                bytes.extend_from_slice(&network.domain_id().to_be_bytes());
            }
            bytes.extend_from_slice(&profile.version.to_be_bytes());
            bytes.extend_from_slice(&profile.profile_hash);
        }
        keccak256(&[b"SCCP/LC/ACTIVE_PROFILES/V1", &bytes])
    }
}

/// The running release cannot verify under an active profile version (§4.13.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SccpLcProfileUnavailableV1 {
    /// The active policy lacks its matching unrestricted runtime verifier.
    NotSelected {
        /// Network of the version.
        network: SccpNetworkV1,
        /// Active version.
        version: u32,
    },
    /// The release does not compile this version.
    NotCompiled {
        /// Network of the version.
        network: SccpNetworkV1,
        /// Active version.
        version: u32,
    },
    /// The release compiles this version with other content than world state recorded.
    HashMismatch {
        /// Network of the version.
        network: SccpNetworkV1,
        /// Active version.
        version: u32,
    },
}

impl fmt::Display for SccpLcProfileUnavailableV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSelected { network, version } => write!(
                formatter,
                "the runtime selection lacks the {} verifier for light-client profile version {version}",
                network.profile_key()
            ),
            Self::NotCompiled { network, version } => write!(
                formatter,
                "this release does not compile {} light-client profile version {version}",
                network.profile_key()
            ),
            Self::HashMismatch { network, version } => write!(
                formatter,
                "this release compiles {} light-client profile version {version} with another \
                 profile hash",
                network.profile_key()
            ),
        }
    }
}

impl std::error::Error for SccpLcProfileUnavailableV1 {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ethereum_native::EthereumFork;

    #[test]
    fn mainnet_schedule_matches_the_consensus_config() {
        let schedule = ETHEREUM_MAINNET.schedule().expect("valid mainnet schedule");
        assert_eq!(
            schedule.genesis_validators_root(),
            ETHEREUM_MAINNET_GENESIS_VALIDATORS_ROOT
        );
        // Fulu activated at 2025-12-03T21:49:11Z.
        assert_eq!(
            ETHEREUM_MAINNET.slot_start_ms(411_392 * 32),
            Some(1_764_798_551_000)
        );
        assert_eq!(
            schedule.fork_at_slot(411_392 * 32).map(|(fork, _)| fork),
            Ok(EthereumFork::Fulu)
        );
        assert_eq!(
            schedule
                .fork_at_slot(411_392 * 32 - 1)
                .map(|(fork, _)| fork),
            Ok(EthereumFork::Electra)
        );
        assert_eq!(
            ETHEREUM_MAINNET.history_contract_active_from_ms(),
            Some(1_746_612_311_000)
        );
    }

    #[test]
    fn sepolia_and_gloas_schedules_match_the_consensus_config() {
        // The epochs, versions and roots are those of two independent beacon servers of each
        // network, read on 2026-12-31.
        let sepolia = ETHEREUM_SEPOLIA.schedule().expect("valid Sepolia schedule");
        assert_eq!(ETHEREUM_SEPOLIA.network(), SccpNetworkV1::EthereumSepolia);
        assert_eq!(
            sepolia.genesis_validators_root(),
            ETHEREUM_SEPOLIA_GENESIS_VALIDATORS_ROOT
        );
        // 2026-10-06T13:53:36Z and 2027-01-26T14:40:23Z.
        for (profile, epoch, before, after, start_ms) in [
            (
                ETHEREUM_SEPOLIA,
                353_024,
                [0x90, 0, 0, 0x75],
                [0x90, 0, 0, 0x76],
                1_791_294_816_000,
            ),
            (
                ETHEREUM_MAINNET_V2,
                505_600,
                [6, 0, 0, 0],
                [7, 0, 0, 0],
                1_800_974_423_000,
            ),
        ] {
            let schedule = profile.schedule().expect("valid schedule");
            assert_eq!(profile.slot_start_ms(epoch * 32), Some(start_ms));
            let (fork, activation) = schedule.fork_at_slot(epoch * 32 - 1).expect("Fulu");
            assert_eq!((fork, activation.version()), (EthereumFork::Fulu, before));
            let (fork, activation) = schedule.fork_at_slot(epoch * 32).expect("Gloas");
            assert_eq!((fork, activation.version()), (EthereumFork::Gloas, after));
            assert!(profile.supports_slot(epoch * 32));
            // A sync-committee period starts with the fork, so no committee is taught by an
            // update that mixes both header layouts.
            assert_eq!(epoch % 256, 0);
        }
        // Version 1 of mainnet claims this time but knows no fork after Fulu.
        assert_eq!(
            ETHEREUM_MAINNET
                .schedule()
                .expect("version 1")
                .fork_at_slot(505_600 * 32)
                .map(|(fork, _)| fork),
            Ok(EthereumFork::Fulu)
        );
        let until = ETHEREUM_SEPOLIA.supported_until_ms().expect("time");
        assert!(until > 1_814_313_600_000 && until <= 1_814_313_600_000 + 384_000);
        // Prague activated on Sepolia at 2025-03-05T07:29:36Z.
        assert_eq!(
            ETHEREUM_SEPOLIA.history_contract_active_from_ms(),
            Some(1_741_159_776_000)
        );
    }

    #[test]
    fn ethereum_profile_hashes_are_frozen_and_bind_the_network() {
        for (profile, length, hash) in [
            (
                ETHEREUM_MAINNET,
                255,
                [
                    0xe7, 0xe0, 0x4e, 0xc6, 0x5e, 0x85, 0x12, 0x48, 0x55, 0xe0, 0xc7, 0x50, 0xa6,
                    0x3d, 0xe3, 0x7a, 0x44, 0x85, 0xbe, 0xcc, 0x8e, 0xc6, 0x98, 0x83, 0x5f, 0x58,
                    0x9e, 0x6e, 0x61, 0x8b, 0x43, 0x1c,
                ],
            ),
            (
                ETHEREUM_MAINNET_V2,
                292,
                [
                    0x98, 0xd2, 0x99, 0xef, 0x82, 0x8a, 0xa7, 0xba, 0x9e, 0x3b, 0x42, 0x39, 0x55,
                    0x9f, 0xeb, 0x7f, 0xda, 0xe2, 0xef, 0xd3, 0x42, 0xa7, 0x27, 0x2f, 0x6d, 0x33,
                    0x66, 0xb3, 0x10, 0xd3, 0x4e, 0x0f,
                ],
            ),
            (
                ETHEREUM_SEPOLIA,
                292,
                [
                    0xd0, 0x38, 0x0c, 0x6d, 0x04, 0x7d, 0xb5, 0x08, 0xbb, 0xb8, 0xf1, 0xee, 0x50,
                    0xfd, 0xde, 0x67, 0x57, 0x04, 0xbb, 0xdb, 0x1d, 0x6d, 0xbe, 0x85, 0xf4, 0x0d,
                    0x6d, 0x95, 0xae, 0x81, 0x9f, 0x0e,
                ],
            ),
        ] {
            assert_eq!(profile.policy_bytes().len(), length);
            assert_eq!(profile.profile_hash(), hash);
        }
        assert!(
            ETHEREUM_MAINNET_V2
                .policy_bytes()
                .starts_with(&ETHEREUM_MAINNET.policy_bytes())
        );
        let profiles = GENESIS_PROFILES.with_ethereum(ETHEREUM_MAINNET_V2);
        assert_eq!(profiles.ethereum, ETHEREUM_MAINNET_V2);
        assert_eq!(profiles.ethereum_sepolia, ETHEREUM_SEPOLIA);
        for (network, expected) in [
            (SccpNetworkV1::EthereumMainnet, Some(&ETHEREUM_MAINNET_V2)),
            (SccpNetworkV1::EthereumSepolia, Some(&ETHEREUM_SEPOLIA)),
            (SccpNetworkV1::BscMainnet, None),
        ] {
            assert_eq!(profiles.ethereum_for(network), expected);
        }
        // A profile stored under another network is never used for it.
        let swapped = SccpChainProfilesV1 {
            ethereum_sepolia: ETHEREUM_MAINNET,
            ..GENESIS_PROFILES
        };
        assert!(
            swapped
                .ethereum_for(SccpNetworkV1::EthereumSepolia)
                .is_none()
        );
    }

    #[test]
    fn slot_and_period_timing_is_exact() {
        let profile = ETHEREUM_MAINNET;
        assert_eq!(profile.slot_start_ms(0), Some(1_606_824_023_000));
        assert_eq!(profile.slot_at_ms(1_606_824_023_000), 0);
        assert_eq!(profile.slot_at_ms(1_606_824_034_999), 0);
        assert_eq!(profile.slot_at_ms(1_606_824_035_000), 1);
        assert_eq!(profile.slot_at_ms(0), 0);
        assert_eq!(EthereumChainProfileV1::period_start_slot(2), Some(16_384));
        assert_eq!(
            profile.period_end_ms(0),
            profile.slot_start_ms(8_192),
            "period 0 ends when period 1 starts"
        );
        assert_eq!(profile.period_start_ms(1), profile.period_end_ms(0));
        assert_eq!(profile.slot_start_ms(u64::MAX), None);
        assert_eq!(profile.period_end_ms(u64::MAX), None);
    }

    #[test]
    fn supported_until_is_an_inclusive_epoch_bound() {
        let profile = ETHEREUM_MAINNET.with_supported_until_epoch(10);
        assert_eq!(profile.supported_until_ms(), profile.slot_start_ms(11 * 32));
        // 2027-06-30T00:00:00Z falls inside the last supported epoch.
        let until = ETHEREUM_MAINNET.supported_until_ms().expect("time");
        assert!(until > 1_814_313_600_000 && until <= 1_814_313_600_000 + 384_000);
        assert_eq!(
            ETHEREUM_MAINNET
                .with_supported_until_epoch(u64::MAX)
                .supported_until_ms(),
            None
        );
        assert!(profile.supports_slot(10 * 32 + 31));
        assert!(!profile.supports_slot(11 * 32));
        assert!(ETHEREUM_MAINNET.supports_slot(478_462 * 32));
        assert!(!ETHEREUM_MAINNET.supports_slot((ETHEREUM_MAINNET_SUPPORTED_UNTIL_EPOCH + 1) * 32));
    }

    #[test]
    fn bsc_window_and_epochs_are_inclusive() {
        let profile = BSC_MAINNET;
        assert!(profile.supports_time(BSC_MAINNET_SUPPORTED_FROM_MS));
        assert!(!profile.supports_time(BSC_MAINNET_SUPPORTED_FROM_MS - 1));
        assert!(profile.supports_time(BSC_MAINNET_SUPPORTED_UNTIL_MS));
        assert!(!profile.supports_time(BSC_MAINNET_SUPPORTED_UNTIL_MS + 1));
        assert!(profile.with_supported_from_ms(0).supports_time(0));
        assert!(profile.is_epoch_checkpoint(52_000_000));
        assert!(!profile.is_epoch_checkpoint(52_000_001));
        assert!(
            profile
                .policy_bytes()
                .starts_with(b"SCCP/LC/PROFILE/BSC/V1")
        );
    }

    #[test]
    fn ton_testnet_profile_hash_binds_its_zerostate_and_global_id() {
        let swapped = SccpChainProfilesV1 {
            ton_testnet: TON_MAINNET,
            ..GENESIS_PROFILES
        };
        assert!(swapped.ton_for(SccpNetworkV1::TonTestnet).is_none());
        assert_eq!(
            TON_TESTNET.profile_hash(),
            [
                0x24, 0xb3, 0xc7, 0x8f, 0xcd, 0xf4, 0x09, 0xc2, 0x87, 0x0e, 0x4e, 0x32, 0xaa, 0x84,
                0x00, 0x47, 0x2b, 0xa2, 0x19, 0x60, 0x75, 0x43, 0x73, 0x90, 0xe2, 0x9f, 0x33, 0xac,
                0xce, 0xc1, 0x6d, 0x18
            ]
        );
        for mutated in [
            TonChainProfileV1 {
                network: SccpNetworkV1::TonMainnet,
                ..TON_TESTNET
            },
            TonChainProfileV1 {
                zerostate_root_hash: TON_MAINNET.zerostate_root_hash,
                ..TON_TESTNET
            },
            TonChainProfileV1 {
                zerostate_file_hash: TON_MAINNET.zerostate_file_hash,
                ..TON_TESTNET
            },
        ] {
            assert_ne!(mutated.profile_hash(), TON_TESTNET.profile_hash());
        }
    }

    #[test]
    fn solana_epochs_follow_the_schedule_of_the_cluster() {
        let profile = SOLANA_TESTNET;
        assert_eq!(profile.network(), SccpNetworkV1::SolanaTestnet);
        assert_eq!(profile.epoch_of(524_255), None, "a shorter warm-up epoch");
        assert_eq!(profile.epoch_of(524_256), Some(14));
        assert_eq!(profile.epoch_of(524_256 + 431_999), Some(14));
        assert_eq!(profile.epoch_of(524_256 + 432_000), Some(15));
        // Reported by the cluster on 2026-12-30.
        assert_eq!(profile.epoch_of(482_639_825), Some(1_130));
        assert_eq!(profile.first_slot(1_130), Some(482_636_256));
        assert_eq!(profile.first_slot(13), None);
        assert_eq!(profile.first_slot(u64::MAX), None);
        assert_eq!(profile.with_schedule(0, 0, 0).epoch_of(7), None);
        let other = profile.with_schedule(1, 32, 64);
        assert_eq!(
            (other.epoch_of(95), other.first_slot(2)),
            (Some(1), Some(96))
        );
    }

    #[test]
    fn a_solana_profile_hash_binds_every_field() {
        let base = SOLANA_TESTNET;
        assert_eq!(base.profile_hash(), keccak256(&[&base.policy_bytes()]));
        assert_eq!(base.policy_bytes().len(), 25 + 32 + 8 * 8);
        let mut other_cluster = base;
        other_cluster.genesis_hash[0] ^= 1;
        for mutated in [
            other_cluster,
            base.with_schedule(15, 524_256, 432_000),
            base.with_schedule(14, 524_257, 432_000),
            base.with_schedule(14, 524_256, 432_001),
            base.with_supported_until_ms(1),
        ] {
            assert_ne!(mutated.profile_hash(), base.profile_hash());
        }
        let profiles = GENESIS_PROFILES.with_solana(other_cluster);
        assert_eq!(profiles.solana_testnet, other_cluster);
        assert_eq!(profiles.ton_testnet, GENESIS_PROFILES.ton_testnet);
    }

    #[test]
    fn profile_hash_binds_every_profile_field() {
        let genesis = *SccpChainProfilesV1::genesis();
        assert_eq!(
            genesis.ethereum.profile_hash(),
            keccak256(&[&genesis.ethereum.policy_bytes()])
        );
        let extended = ETHEREUM_MAINNET.with_supported_until_epoch(600_000);
        assert_ne!(extended.profile_hash(), ETHEREUM_MAINNET.profile_hash());
        let mut other_root = ETHEREUM_MAINNET;
        other_root.genesis_validators_root[0] ^= 1;
        assert_ne!(other_root.profile_hash(), ETHEREUM_MAINNET.profile_hash());
        assert_ne!(
            BSC_MAINNET.with_supported_until_ms(1).profile_hash(),
            BSC_MAINNET.profile_hash()
        );
        assert_ne!(
            TON_MAINNET.with_supported_until_ms(1).profile_hash(),
            TON_MAINNET.profile_hash()
        );
    }

    /// Ethereum versions of a later release that appends version 3.
    const EXTENDED_ETHEREUM: [EthereumChainProfileV1; 3] = [
        ETHEREUM_MAINNET,
        ETHEREUM_MAINNET_V2,
        ETHEREUM_MAINNET_V2.with_supported_until_epoch(ETHEREUM_MAINNET_SUPPORTED_UNTIL_EPOCH + 1),
    ];
    /// Sepolia versions of a later release that appends version 3.
    const EXTENDED_SEPOLIA: [EthereumChainProfileV1; 3] = [
        ETHEREUM_SEPOLIA,
        ETHEREUM_SEPOLIA_V2,
        ETHEREUM_SEPOLIA.with_supported_until_epoch(ETHEREUM_SEPOLIA_V2_SUPPORTED_UNTIL_EPOCH + 1),
    ];
    /// BSC versions of a later release that appends version 2.
    const EXTENDED_BSC: [BscChainProfileV1; 2] = [
        BSC_MAINNET,
        BSC_MAINNET.with_supported_until_ms(BSC_MAINNET_SUPPORTED_UNTIL_MS + 1),
    ];
    /// TON versions of a later release that appends version 2.
    const EXTENDED_TON: [TonChainProfileV1; 2] = [
        TON_MAINNET,
        TON_MAINNET.with_supported_until_ms(TON_MAINNET_SUPPORTED_UNTIL_MS + 1),
    ];
    /// Solana versions of a later release that appends version 5.
    const EXTENDED_SOLANA: [SolanaChainProfileV1; 5] = [
        SOLANA_TESTNET,
        SOLANA_TESTNET_V2,
        SOLANA_TESTNET_V3,
        SOLANA_TESTNET_V4,
        SOLANA_TESTNET.with_supported_until_ms(SOLANA_TESTNET_V4.supported_until_ms + 1),
    ];
    /// TON testnet versions of a later release that appends version 4.
    const EXTENDED_TON_TESTNET: [TonChainProfileV1; 4] = [
        TON_TESTNET,
        TON_TESTNET_V2,
        TON_TESTNET_V3,
        TON_TESTNET_V3.with_supported_until_ms(TON_TESTNET_V3.supported_until_ms + 1),
    ];
    /// A later release: one more version of every network than this release compiles.
    const EXTENDED: SccpLcProfileCatalogV1<'static> = SccpLcProfileCatalogV1 {
        ethereum: &EXTENDED_ETHEREUM,
        bsc: &EXTENDED_BSC,
        ton: &EXTENDED_TON,
        ton_testnet: &EXTENDED_TON_TESTNET,
        solana_testnet: &EXTENDED_SOLANA,
        ethereum_sepolia: &EXTENDED_SEPOLIA,
    };

    #[test]
    fn supported_until_is_the_first_unsupported_instant_per_network() {
        let genesis = *SccpChainProfilesV1::genesis();
        assert_eq!(
            genesis.supported_until_ms(SccpNetworkV1::EthereumMainnet),
            ETHEREUM_MAINNET.supported_until_ms()
        );
        assert_eq!(
            genesis.supported_until_ms(SccpNetworkV1::EthereumSepolia),
            ETHEREUM_SEPOLIA.supported_until_ms()
        );
        for (network, inclusive) in [
            (SccpNetworkV1::BscMainnet, BSC_MAINNET_SUPPORTED_UNTIL_MS),
            (SccpNetworkV1::TonMainnet, TON_MAINNET_SUPPORTED_UNTIL_MS),
            (SccpNetworkV1::TonTestnet, TON_TESTNET.supported_until_ms),
            (
                SccpNetworkV1::SolanaTestnet,
                SOLANA_TESTNET.supported_until_ms,
            ),
        ] {
            assert_eq!(genesis.supported_until_ms(network), Some(inclusive + 1));
        }
        assert_eq!(genesis.supported_until_ms(SccpNetworkV1::SoraTaira), None);
        assert_eq!(
            genesis
                .with_ton(TON_MAINNET.with_supported_until_ms(u64::MAX))
                .supported_until_ms(SccpNetworkV1::TonMainnet),
            None
        );
    }

    #[test]
    fn taira_ton_v2_matches_the_enacted_hash_and_exact_bootstrap_deadline() {
        let network = SccpNetworkV1::TonTestnet;
        let catalog = SccpLcProfileCatalogV1::compiled();
        let expected = [
            0xd2, 0x1c, 0x18, 0x06, 0xc4, 0x17, 0xed, 0xca, 0xaa, 0xda, 0x6b, 0xc7, 0xf5, 0x83,
            0xaf, 0x28, 0x53, 0xea, 0x2d, 0xdf, 0x3b, 0xb8, 0x53, 0x1c, 0x7c, 0x42, 0xf5, 0x29,
            0x32, 0xca, 0x57, 0x95,
        ];
        assert_eq!(catalog.profile_hash(network, 2), Some(expected));
        assert_eq!(catalog.profile_hash(SccpNetworkV1::TonMainnet, 2), None);
        let v2 = SccpLcProfileRefV1 {
            version: 2,
            profile_hash: expected,
        };
        let selected = catalog.genesis().with(network, v2);
        assert_eq!(
            catalog.resolve(&selected),
            Ok(GENESIS_PROFILES.with_ton(TON_TESTNET_V2))
        );
        assert_eq!(catalog.resolve(&catalog.genesis()), Ok(GENESIS_PROFILES));
        assert!(
            catalog
                .resolve(&catalog.genesis().with(
                    network,
                    SccpLcProfileRefV1 {
                        version: 2,
                        profile_hash: TON_TESTNET.profile_hash()
                    }
                ))
                .is_err()
        );
        assert_eq!(TON_MAINNET.policy_bytes().len(), 130);
        assert_eq!(TON_TESTNET.policy_bytes().len(), 130);
        assert_eq!(TON_TESTNET_V2.policy_bytes().len(), 162);
        assert!(
            TON_TESTNET_V2
                .policy_bytes()
                .starts_with(&TON_TESTNET.policy_bytes())
        );
        // Exact config from the key block registered at 21,669.
        assert_eq!(
            TON_TESTNET_V2.stale_from_ms(1_796_959_755, 1_800),
            1_797_562_755_000
        );
        assert_eq!(
            TON_TESTNET.stale_from_ms(1_796_959_755, 1_800),
            1_796_957_955_000
        );
        assert_eq!(
            TON_MAINNET.stale_from_ms(1_796_959_755, 1_800),
            1_796_957_955_000
        );
        assert_eq!(
            TON_TESTNET_V2.freshness_after_round_ms(1_800),
            Some(603_000_000)
        );
        assert_eq!(TON_TESTNET.freshness_after_round_ms(1_800), None);
        assert_eq!(TON_MAINNET.freshness_after_round_ms(3_600), None);
    }

    /// Signed selections name these hashes, so no release edits a version. Each later version
    /// extends its predecessor and changes nothing else.
    #[test]
    fn later_testnet_versions_are_frozen_and_only_extend_the_end() {
        const DAY_MS: u64 = 86_400_000;
        let catalog = SccpLcProfileCatalogV1::compiled();
        for (network, version, hash) in [
            (
                SccpNetworkV1::SolanaTestnet,
                1,
                [
                    0x7c, 0x06, 0xf6, 0x78, 0x2a, 0xcc, 0xf1, 0xfc, 0x5b, 0x20, 0x93, 0xb4, 0xe7,
                    0x26, 0xd5, 0x03, 0xae, 0x7c, 0x4b, 0x2f, 0xf9, 0x55, 0x5e, 0x33, 0x96, 0xd2,
                    0x27, 0x44, 0x2f, 0x0d, 0x18, 0xfb,
                ],
            ),
            (
                SccpNetworkV1::SolanaTestnet,
                2,
                [
                    0xa9, 0xb3, 0x8c, 0x79, 0x09, 0x78, 0x55, 0x6e, 0xa3, 0x6f, 0x5a, 0x3e, 0x30,
                    0x75, 0xfc, 0x41, 0x6e, 0x4a, 0xe1, 0xf2, 0xa9, 0x0f, 0x0b, 0x50, 0x84, 0xc5,
                    0xd2, 0xe8, 0xc1, 0x4e, 0x56, 0x8a,
                ],
            ),
            (
                SccpNetworkV1::SolanaTestnet,
                3,
                [
                    0x40, 0x35, 0x30, 0xe9, 0x5a, 0x92, 0x45, 0x42, 0xdd, 0xd9, 0xc1, 0x19, 0xd8,
                    0xb5, 0xd3, 0x43, 0xd9, 0x46, 0xa0, 0xe9, 0x1e, 0xc4, 0xc2, 0xf1, 0x97, 0x6f,
                    0x82, 0x47, 0x21, 0xc5, 0x9f, 0x72,
                ],
            ),
            (
                SccpNetworkV1::SolanaTestnet,
                4,
                [
                    0xce, 0x3f, 0x26, 0xce, 0xa9, 0x59, 0xa8, 0x83, 0xfa, 0x60, 0x8c, 0xda, 0x1e,
                    0x72, 0x59, 0xe4, 0x72, 0xaa, 0xac, 0x4e, 0x75, 0x72, 0x1a, 0x14, 0x85, 0xa0,
                    0x78, 0x38, 0xa3, 0x26, 0x50, 0xfe,
                ],
            ),
            (
                SccpNetworkV1::TonTestnet,
                3,
                [
                    0x09, 0xa4, 0xcb, 0xea, 0x24, 0xee, 0xb2, 0xe0, 0x79, 0x26, 0x77, 0xbd, 0xa2,
                    0x80, 0xd1, 0xca, 0x03, 0x7b, 0x6b, 0xe7, 0x52, 0xe2, 0x92, 0xc0, 0x80, 0x11,
                    0xe3, 0x09, 0xc4, 0x3c, 0x4a, 0x40,
                ],
            ),
            (
                SccpNetworkV1::EthereumSepolia,
                2,
                [
                    0xa5, 0x78, 0x0d, 0x7f, 0x7b, 0x80, 0x7a, 0xd8, 0x01, 0x67, 0xd2, 0x67, 0x71,
                    0xac, 0xc9, 0xc9, 0x03, 0x08, 0x32, 0x05, 0xd0, 0x29, 0x4f, 0xa7, 0xa4, 0x89,
                    0x9e, 0x32, 0xb9, 0x0f, 0xd4, 0xf0,
                ],
            ),
        ] {
            assert_eq!(
                catalog.profile_hash(network, version),
                Some(hash),
                "{network:?} version {version}"
            );
        }

        // 2027-03-30, 2027-06-28, 2027-09-26 and 2027-12-25.
        for (index, version) in SOLANA_TESTNET_VERSIONS.iter().enumerate() {
            let end = 1_806_364_800_000 + 90 * DAY_MS * u64::try_from(index).unwrap();
            assert_eq!(*version, SOLANA_TESTNET.with_supported_until_ms(end));
        }
        let last_midnight = 1_830_211_200_000;
        assert_eq!(
            TON_TESTNET_V3,
            TonChainProfileV1 {
                supported_until_ms: last_midnight,
                ..TON_TESTNET_V2
            }
        );
        assert_eq!(
            ETHEREUM_SEPOLIA_V2,
            EthereumChainProfileV1 {
                supported_until_epoch: 454_368,
                ..ETHEREUM_SEPOLIA
            }
        );
        // The last supported epoch contains 2027-12-31T00:00:00Z.
        let until = ETHEREUM_SEPOLIA_V2.supported_until_ms().expect("time");
        assert!(until > last_midnight && until <= last_midnight + 384_000);
    }

    #[test]
    fn versions_are_append_only_and_numbered_from_one() {
        let compiled = SccpLcProfileCatalogV1::compiled();
        assert_eq!(compiled, COMPILED_CATALOG);
        for network in SCCP_LC_PROFILE_NETWORKS_V1 {
            assert!(compiled.latest_version(network) >= GENESIS_PROFILE_VERSION);
            assert_eq!(compiled.profile_hash(network, 0), None);
            let beyond = compiled.latest_version(network) + 1;
            assert_eq!(compiled.profile_hash(network, beyond), None);
        }
        assert_eq!(compiled.latest_version(SccpNetworkV1::SoraTaira), 0);
        assert_eq!(compiled.profile_hash(SccpNetworkV1::SoraTaira, 1), None);
        assert_eq!(
            compiled.profile_hash(SccpNetworkV1::EthereumMainnet, 1),
            Some(ETHEREUM_MAINNET.profile_hash())
        );
        assert_eq!(
            GENESIS_PROFILES
                .with_ton(TON_TESTNET_V3)
                .with_ethereum(ETHEREUM_MAINNET_V2)
                .with_ethereum(ETHEREUM_SEPOLIA_V2)
                .with_solana(SOLANA_TESTNET_V4),
            LATEST_PROFILES
        );
        assert_eq!(*SccpChainProfilesV1::latest(), LATEST_PROFILES);
        assert_eq!(compiled.resolve(&compiled.genesis()), Ok(GENESIS_PROFILES));

        let extended = EXTENDED;
        for network in SCCP_LC_PROFILE_NETWORKS_V1 {
            let latest = compiled.latest_version(network);
            assert_eq!(extended.latest_version(network), latest + 1);
            for version in 1..=latest {
                assert_eq!(
                    extended.profile_hash(network, version),
                    compiled.profile_hash(network, version),
                    "appending a version never changes an earlier one"
                );
            }
        }
    }

    #[test]
    fn an_appended_version_leaves_the_active_hash_unchanged_until_activated() {
        let compiled = SccpLcProfileCatalogV1::compiled();
        let extended = EXTENDED;
        assert_eq!(extended.genesis(), compiled.genesis());
        assert_eq!(
            extended.genesis().policy_hash(),
            compiled.genesis().policy_hash()
        );
        let v3 = SccpLcProfileRefV1 {
            version: 3,
            profile_hash: EXTENDED_ETHEREUM[2].profile_hash(),
        };
        let activated = extended.genesis().with(SccpNetworkV1::EthereumMainnet, v3);
        assert_ne!(activated.policy_hash(), extended.genesis().policy_hash());
        assert_eq!(activated.get(SccpNetworkV1::EthereumMainnet), Some(v3));
        assert_eq!(activated.get(SccpNetworkV1::SoraTaira), None);
        assert_eq!(
            activated.with(SccpNetworkV1::SoraTaira, v3),
            activated,
            "Taira has no profile"
        );
        let resolved = extended.resolve(&activated).expect("version 3 is compiled");
        assert_eq!(resolved.ethereum, EXTENDED_ETHEREUM[2]);
        assert_eq!(resolved.bsc, BSC_MAINNET);
        // The hash binds the version number as well as the content.
        let renumbered = activated.with(
            SccpNetworkV1::EthereumMainnet,
            SccpLcProfileRefV1 { version: 4, ..v3 },
        );
        assert_ne!(renumbered.policy_hash(), activated.policy_hash());
    }

    /// The digest of a network founded before the later chains existed. Every block commits to it.
    #[test]
    fn a_later_chain_leaves_the_policy_hash_of_older_networks_unchanged() {
        assert_eq!(
            SCCP_LC_PROFILE_NETWORKS_V1[..SCCP_LC_BASELINE_NETWORKS_V1.len()],
            SCCP_LC_BASELINE_NETWORKS_V1
        );
        let genesis = SccpLcProfileCatalogV1::compiled().genesis();
        let mut bytes = Vec::new();
        for network in SCCP_LC_BASELINE_NETWORKS_V1 {
            assert!(is_baseline_network(network));
            let profile = genesis.get(network).expect("baseline profile");
            bytes.extend_from_slice(&1_u32.to_be_bytes());
            bytes.extend_from_slice(&profile.profile_hash);
        }
        let older = keccak256(&[b"SCCP/LC/ACTIVE_PROFILES/V1", &bytes]);
        assert_eq!(genesis.policy_hash(), older);

        let mut digests = vec![older];
        for later in &SCCP_LC_PROFILE_NETWORKS_V1[SCCP_LC_BASELINE_NETWORKS_V1.len()..] {
            assert!(!is_baseline_network(*later));
            let first = genesis.get(*later).expect("compiled profile");
            let other = SccpLcProfileRefV1 {
                profile_hash: [7; 32],
                ..first
            };
            assert_eq!(genesis.with(*later, other).policy_hash(), older);
            // An activation is a decision of the network itself, so its digest names it.
            for activated in [first, other] {
                digests.push(
                    genesis
                        .with(
                            *later,
                            SccpLcProfileRefV1 {
                                version: 2,
                                ..activated
                            },
                        )
                        .policy_hash(),
                );
            }
        }
        let count = digests.len();
        assert_eq!(
            count, 5,
            "Solana testnet and Ethereum Sepolia are later chains"
        );
        digests.sort_unstable();
        digests.dedup();
        assert_eq!(digests.len(), count, "every digest names its network");
    }

    #[test]
    fn resolution_fails_closed_on_an_uncompiled_or_different_version() {
        let compiled = SccpLcProfileCatalogV1::compiled();
        let v3 = SccpLcProfileRefV1 {
            version: 3,
            profile_hash: EXTENDED_ETHEREUM[2].profile_hash(),
        };
        let activated = compiled.genesis().with(SccpNetworkV1::EthereumMainnet, v3);
        let missing = SccpLcProfileUnavailableV1::NotCompiled {
            network: SccpNetworkV1::EthereumMainnet,
            version: 3,
        };
        assert_eq!(compiled.resolve(&activated), Err(missing));
        assert_eq!(
            compiled.check(SccpNetworkV1::EthereumMainnet, v3),
            Err(missing)
        );
        assert!(missing.to_string().contains("ethereum-mainnet"));
        let forged = SccpLcProfileRefV1 {
            version: 1,
            profile_hash: [7; 32],
        };
        let mismatch = SccpLcProfileUnavailableV1::HashMismatch {
            network: SccpNetworkV1::TonMainnet,
            version: 1,
        };
        assert_eq!(
            compiled.resolve(&compiled.genesis().with(SccpNetworkV1::TonMainnet, forged)),
            Err(mismatch)
        );
        assert_eq!(
            compiled.check(SccpNetworkV1::TonMainnet, forged),
            Err(mismatch)
        );
        assert!(mismatch.to_string().contains("another profile hash"));
        assert_eq!(
            compiled.check(SccpNetworkV1::SoraTaira, compiled.genesis().ton),
            Err(SccpLcProfileUnavailableV1::NotCompiled {
                network: SccpNetworkV1::SoraTaira,
                version: 1,
            })
        );
        let empty = SccpLcProfileCatalogV1 {
            ethereum: &[],
            ..compiled
        };
        assert_eq!(empty.genesis().ethereum.profile_hash, [0; 32]);
        assert!(empty.resolve(&empty.genesis()).is_err());
    }
}
