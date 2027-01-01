//! Evidence builders for SCCP v1 (spec §4.13.3–§4.13.5, §7.2, §7.3).
//!
//! Builders fetch raw source-chain data from public RPC and assemble light-client advances,
//! backfills, bootstraps, inbound proofs and void proofs. Their output is untrusted until
//! `iroha_sccp` verifies it.
//!
//! [`SourceChainBuilder`] is the chain-independent entry point the irohad keeper (advances) and
//! the CLI and wallets (bootstraps, advances and evidence) share:
//!
//! - **Advances** are stepped to an [`AdvanceBudgetV1`]: at most `max_updates_per_advance`
//!   items, and the longest prefix of them whose frame fits the byte budget. A light client far
//!   behind therefore catches up over several advances instead of being dropped.
//! - **Evidence** ([`SourceEvidenceV1`]) of one source event picks its anchor from what Taira
//!   stores ([`TairaLightClientView`]): a finality point under a signing set that is still
//!   fresh [`FRESHNESS_MARGIN_MS`] from now, otherwise the nearest retained checkpoint at or
//!   above the event block. When that checkpoint lies beyond one proof's ancestry bound, the
//!   evidence carries `Backfill` segments (at most [`MAX_BACKFILL_SEGMENTS`]) that walk a
//!   checkpoint down to the event first (§4.13.5).
//!
//! [`LightClientReplayV1`] replays a light client locally, so a wallet verifies the evidence with
//! the verifier Taira runs before it pays for a submission (§7.2 step 5).
//!
//! Every builder names its source selections ([`SourceSelection`]): the endpoints its requests
//! start from. A caller whose verification rejected what was built, or whose build failed on what
//! it was served ([`BuildError::another_source_may_help`]), builds again from the next selection.
//! [`build_verified`] does so until every selection had its turn.
//!
//! Builders and local replay require the profiles selected by committed Taira state.
//! Callers resolve those identities against the compiled catalog before construction.

use std::{cell::RefCell, collections::BTreeSet};

use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::{
        inbound::SccpSourceProofBytesV1,
        light_client::{
            SccpLcAdvanceBytesV1, SccpLcBootstrapV1, SccpLcCheckpointV1, SccpLcConsensusSetV1,
            SccpLcHeadV1, SccpLightClientParamsV1, SccpLightClientV1,
        },
    },
};
use iroha_sccp::light_client::{
    self, SccpLcError,
    profile::SccpChainProfilesV1,
    proof::{SccpLcAdvanceV1, SccpLcSegmentV1, SccpVerifiedProofV1},
    solana::SccpLcAttestorsV1,
    state::{
        SccpLcConsensusSetRefV1, SccpLcDeltaV1, SccpLcInitialStateV1, SccpLcMemoryStateV1,
        SccpLcStateView, is_set_fresh,
    },
};

use crate::{RpcError, endpoints::SourceSelection, ton::LiteClientError};

pub mod bsc;
pub mod ethereum;
pub mod ton;
mod verified;
pub use verified::{VerifiedBuildError, build_verified};

/// Clients over endpoint lists that are never contacted, for unit tests.
#[cfg(test)]
pub(crate) mod test_support {
    use crate::{EndpointSet, FailoverPolicy, HttpConfig, HttpTransport};

    /// An HTTP transport over two loopback endpoints, starting at the first.
    pub fn two_endpoint_transport() -> HttpTransport {
        let endpoints = EndpointSet::parse(&["http://127.0.0.1:1", "http://127.0.0.1:2"], &[])
            .expect("loopback endpoints");
        HttpTransport::new(endpoints, HttpConfig::default(), FailoverPolicy::default())
            .expect("transport")
    }
}

/// Margin by which a signing set must outlive the build time before a builder anchors evidence
/// at it, because the submission lands later than it is built (one hour).
pub const FRESHNESS_MARGIN_MS: u64 = 3_600_000;

/// Most `Backfill` segments one piece of evidence carries. Ethereum and BSC segments of 256
/// headers walk 16 320 blocks down; a burn farther below the nearest checkpoint needs a nearer
/// one authenticated with earlier backfill advances (§4.13.2).
pub const MAX_BACKFILL_SEGMENTS: usize = 64;

/// Why a build failed.
#[derive(Debug)]
pub enum BuildError {
    /// An HTTP endpoint failed.
    Rpc(RpcError),
    /// A liteserver failed.
    Lite(LiteClientError),
    /// A response is not the expected JSON.
    Json(String),
    /// A response contradicts itself (hash, root or linkage mismatch).
    Inconsistent(String),
    /// The endpoint does not have the needed data, or not yet, or what it has cannot be proven to
    /// the light client Taira stores. That judgement rests on unauthenticated data, such as the
    /// block or the finality the endpoint named, so another endpoint may lead to another one.
    NotServed(String),
    /// The endpoint has nothing beyond the light client's head. Either it lags, or the source
    /// chain finalized nothing since that an advance could carry.
    UpToDate(String),
    /// Every endpoint was asked already, or Taira's own state rules the build out. Another source
    /// selection cannot change that.
    Unavailable(String),
}

impl BuildError {
    /// Whether building from another source selection can succeed.
    #[must_use]
    pub fn another_source_may_help(&self) -> bool {
        match self {
            Self::Json(_) | Self::Inconsistent(_) | Self::NotServed(_) | Self::UpToDate(_) => true,
            Self::Rpc(error) => error.discredits_endpoint(),
            Self::Lite(error) => error.discredits_server(),
            Self::Unavailable(_) => false,
        }
    }
}

/// Why each way to anchor one event failed.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    /// The stored light client rules this way out.
    fn state(&mut self, reason: String) {
        self.0.push(reason);
    }

    /// Building `what` failed.
    fn build(&mut self, what: impl core::fmt::Display, error: &BuildError) {
        self.0.push(format!("{what}: {error}"));
    }

    /// The stored light client was only compared with served data, so every reason depends on
    /// the endpoint.
    fn into_error(self) -> BuildError {
        BuildError::NotServed(self.0.join("; "))
    }
}

impl core::fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Rpc(error) => write!(formatter, "RPC: {error}"),
            Self::Lite(error) => write!(formatter, "liteserver: {error}"),
            Self::Json(detail) => write!(formatter, "malformed JSON: {detail}"),
            Self::Inconsistent(detail) => write!(formatter, "inconsistent response: {detail}"),
            Self::NotServed(detail) => write!(formatter, "not served: {detail}"),
            Self::UpToDate(detail) => write!(formatter, "nothing to advance to: {detail}"),
            Self::Unavailable(detail) => write!(formatter, "unavailable: {detail}"),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<RpcError> for BuildError {
    fn from(error: RpcError) -> Self {
        match error {
            RpcError::Inconsistent { detail } => Self::Inconsistent(detail),
            error => Self::Rpc(error),
        }
    }
}

impl From<LiteClientError> for BuildError {
    fn from(error: LiteClientError) -> Self {
        Self::Lite(error)
    }
}

/// Bounds of one advance: the item count Taira accepts and the submitter's byte budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdvanceBudgetV1 {
    /// Most items: Ethereum updates, BSC steps or TON hops.
    pub max_items: usize,
    /// Most canonical bytes of the advance frame.
    pub max_bytes: usize,
    /// Accept the items that were finished before a source failed. A lane that submits advance
    /// after advance gains ground with them. Otherwise the failure fails the build.
    pub partial: bool,
}

impl AdvanceBudgetV1 {
    /// The budget of a light client with `params` (`max_updates_per_advance` and
    /// `max_advance_bytes`), with the byte bound lowered to `local_max_bytes` (the keeper's
    /// `max_advance_bytes`, §4.13.4). It accepts partial advances.
    #[must_use]
    pub fn for_params(params: &SccpLightClientParamsV1, local_max_bytes: usize) -> Self {
        Self {
            max_items: usize::try_from(params.max_updates_per_advance).unwrap_or(usize::MAX),
            max_bytes: usize::try_from(params.max_advance_bytes)
                .unwrap_or(usize::MAX)
                .min(local_max_bytes),
            partial: true,
        }
    }

    /// The same bounds for an advance that no source failure cut short.
    #[must_use]
    pub const fn whole(self) -> Self {
        Self {
            partial: false,
            ..self
        }
    }
}

/// Frame the longest prefix of `items` (at most `budget.max_items` of them) whose advance fits
/// `budget.max_bytes`. Every advance kind is valid on any prefix of its items, because each item
/// is verified only against stored data and the items before it.
///
/// # Errors
///
/// [`BuildError::NotServed`] when there is nothing to advance, or when not even the first item
/// fits: its size is what the endpoint served, and another one may serve a smaller item.
pub fn fit_advance<T: Clone>(
    mut items: Vec<T>,
    budget: AdvanceBudgetV1,
    frame: impl Fn(Vec<T>) -> SccpLcAdvanceV1,
) -> Result<SccpLcAdvanceBytesV1, BuildError> {
    items.truncate(budget.max_items);
    let mut last_error = None;
    while !items.is_empty() {
        match frame(items.clone()).to_bytes() {
            Ok(bytes) if bytes.len() <= budget.max_bytes => return Ok(bytes),
            Ok(bytes) => last_error = Some(format!("{} bytes", bytes.len())),
            Err(error) => last_error = Some(error.to_string()),
        }
        items.pop();
    }
    Err(match last_error {
        None => BuildError::NotServed("nothing to advance".into()),
        Some(detail) => BuildError::NotServed(format!(
            "an advance item within {} bytes ({detail})",
            budget.max_bytes
        )),
    })
}

/// Whether a signing set superseded at source time `expiry_ms` (`None`: current) is still fresh
/// [`FRESHNESS_MARGIN_MS`] after `now_ms` under `ws_bound_ms` (§4.13.2).
#[must_use]
pub fn fresh_with_margin(expiry_ms: Option<u64>, ws_bound_ms: u64, now_ms: u64) -> bool {
    is_set_fresh(
        expiry_ms,
        ws_bound_ms,
        now_ms.saturating_add(FRESHNESS_MARGIN_MS),
    )
}

/// `Backfill` segments that bring a stored checkpoint within one proof's reach of an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackfillPlanV1 {
    /// Segments `(first, last)` in submission order: the first ends at the stored checkpoint,
    /// each later one at the checkpoint the previous one records (its first header).
    pub segments: Vec<(u64, u64)>,
    /// The checkpoint the proof anchors at, at most `reach` blocks above the event.
    pub anchor: u64,
}

/// Plan `Backfill` segments of at most `segment_headers` headers from the stored checkpoint
/// `checkpoint` down until it lies at most `reach` blocks above `event` (the proof's ancestry
/// bound: Ethereum 256 and BSC 255 with the default parameters).
///
/// # Errors
///
/// [`BuildError::Inconsistent`] for a checkpoint below the event or segments shorter than two
/// headers; [`BuildError::NotServed`] when more than [`MAX_BACKFILL_SEGMENTS`] are needed.
pub fn plan_backfill(
    event: u64,
    checkpoint: u64,
    reach: u64,
    segment_headers: u64,
) -> Result<BackfillPlanV1, BuildError> {
    if checkpoint < event {
        return Err(BuildError::Inconsistent(format!(
            "checkpoint {checkpoint} lies below event block {event}"
        )));
    }
    if segment_headers < 2 {
        return Err(BuildError::Inconsistent(
            "a backfill segment needs at least two headers".into(),
        ));
    }
    let step = segment_headers - 1;
    let needed = (checkpoint - event).saturating_sub(reach).div_ceil(step);
    if needed > MAX_BACKFILL_SEGMENTS as u64 {
        let first = checkpoint.saturating_sub(step).max(event);
        return Err(BuildError::NotServed(format!(
            "event block {event} lies {} blocks below the nearest stored checkpoint {checkpoint}: \
             {needed} backfill segments exceed {MAX_BACKFILL_SEGMENTS}; start with \
             iroha sccp light-client backfill --network <source> --first-height {first} \
             --checkpoint-height {checkpoint}, then rebuild against the nearer anchor",
            checkpoint - event
        )));
    }
    let mut segments = Vec::new();
    let mut anchor = checkpoint;
    while anchor - event > reach {
        let first = anchor.saturating_sub(step).max(event);
        segments.push((first, anchor));
        anchor = first;
    }
    Ok(BackfillPlanV1 { segments, anchor })
}

/// Frame one `Backfill` advance.
///
/// # Errors
///
/// [`BuildError::Inconsistent`] when the frame exceeds the advance wrapper.
pub fn backfill_bytes(segment: SccpLcSegmentV1) -> Result<SccpLcAdvanceBytesV1, BuildError> {
    SccpLcAdvanceV1::Backfill { segment }
        .to_bytes()
        .map_err(|error| BuildError::Inconsistent(format!("backfill frame: {error}")))
}

/// What Taira stores about one light client, as evidence builders read it: from Torii
/// (`GET /v1/sccp/light-clients/{network}`, `/sets` and `/checkpoints?covering=N`, §6) or from a
/// local [`LightClientReplayV1`].
pub trait TairaLightClientView {
    /// The stored light client.
    ///
    /// # Errors
    ///
    /// The read failed.
    fn light_client(&self) -> Result<SccpLightClientV1, BuildError>;

    /// The stored signing sets.
    ///
    /// # Errors
    ///
    /// The read failed.
    fn sets(&self) -> Result<Vec<SccpLcConsensusSetV1>, BuildError>;

    /// The lowest retained checkpoint at or above `source_height`; `None` when there is none
    /// (the head is below it, or retention pruned every checkpoint above it).
    ///
    /// # Errors
    ///
    /// The read failed.
    fn checkpoint_covering(
        &self,
        source_height: u64,
    ) -> Result<Option<SccpLcCheckpointV1>, BuildError>;
}

/// One source event to prove (§4.12.2, §4.16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceEventRefV1 {
    /// An Ethereum or BSC receipt's `SccpTransferToTaira` log or run of `SccpVoided` logs.
    Evm {
        /// Transaction hash.
        tx_hash: [u8; 32],
        /// Selected logs.
        event: ethereum::EthereumEventV1,
    },
    /// A TON minter transaction's `sccp_transfer_to_taira` or `sccp_voided` external-out
    /// message.
    Ton {
        /// Minter account (workchain 0).
        minter: [u8; 32],
        /// Logical time of the transaction.
        lt: u64,
        /// Transaction hash.
        hash: [u8; 32],
        /// Index of the external-out message.
        message_index: u16,
    },
    /// A burn or void that Solana's program recorded in an account.
    Solana {
        /// The registered program, which owns the account.
        program: [u8; 32],
        /// Its route account.
        route: [u8; 32],
        /// Address of the record's account.
        record: [u8; 32],
    },
}

/// Evidence of one source event, ready to submit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceEvidenceV1 {
    /// `Backfill` advances to submit first, in order, each as its own
    /// `AdvanceSccpLightClientV1` (a backfill does not move the head).
    pub backfills: Vec<SccpLcAdvanceBytesV1>,
    /// The inbound or void proof.
    pub proof: SccpSourceProofBytesV1,
}

/// The chain-independent builder entry points shared by the irohad keeper, the CLI and wallets.
pub trait SourceChainBuilder: SourceSelection {
    /// The source network.
    fn network(&self) -> SccpNetworkV1;

    /// Build the `InitializeLightClient` bootstrap of the latest finalized source block.
    ///
    /// # Errors
    ///
    /// Any endpoint failure or inconsistent response.
    fn bootstrap(&self) -> Result<SccpLcBootstrapV1, BuildError>;

    /// Build the next advance of a light client at `head`, stepped to `budget`.
    ///
    /// # Errors
    ///
    /// Any endpoint failure, an inconsistent response, or [`BuildError::UpToDate`] when the
    /// source has nothing beyond `head`. A stale endpoint keeps serving data that verifies, so
    /// only this comparison tells a caller to move on.
    fn advance(
        &self,
        head: &SccpLcHeadV1,
        budget: AdvanceBudgetV1,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError>;

    /// Build the evidence of `event` against the light client Taira stores, anchored where the
    /// signing set is still fresh [`FRESHNESS_MARGIN_MS`] after `now_ms` (§4.13.5).
    ///
    /// # Errors
    ///
    /// Any endpoint failure, an inconsistent response, an event of another chain, or an event
    /// that no stored set or checkpoint can anchor.
    fn evidence(
        &self,
        event: &SourceEventRefV1,
        light_client: &dyn TairaLightClientView,
        now_ms: u64,
    ) -> Result<SourceEvidenceV1, BuildError>;
}

/// A local replay of one Taira light client, for the evidence of one route it serves.
///
/// It holds what Taira stores (seeded from Torii, or from a bootstrap and advances) and indexes
/// its sets and checkpoints, so it answers [`TairaLightClientView`] and verifies evidence with
/// the verifier Taira runs before anything is submitted.
#[derive(Clone, Debug)]
pub struct LightClientReplayV1 {
    profiles: SccpChainProfilesV1,
    route: SccpNetworkV1,
    state: SccpLcMemoryStateV1,
    set_ids: BTreeSet<u64>,
    checkpoints: BTreeSet<u64>,
}

impl LightClientReplayV1 {
    /// A replay of `route`'s source chain: its `light_client` with the stored `sets` and the
    /// known `checkpoints`.
    #[must_use]
    pub fn new(
        profiles: &SccpChainProfilesV1,
        route: SccpNetworkV1,
        light_client: SccpLightClientV1,
        sets: Vec<SccpLcConsensusSetV1>,
        checkpoints: Vec<SccpLcCheckpointV1>,
    ) -> Self {
        let mut replay = Self::empty(profiles, route);
        replay
            .state
            .set_light_client(replay.network(), light_client);
        replay.apply(&SccpLcDeltaV1 {
            new_sets: sets,
            checkpoints,
            ..SccpLcDeltaV1::default()
        });
        replay
    }

    /// The same replay with the committee whose signatures count for Solana (§4.13.6). Without
    /// one, every proof and advance of an attested network is refused.
    #[must_use]
    pub fn with_attestors(mut self, attestors: Option<SccpLcAttestorsV1>) -> Self {
        self.state.set_attestors(attestors);
        self
    }

    /// A replay of `route`'s light client installed from `initial`.
    #[must_use]
    pub fn installed(
        profiles: &SccpChainProfilesV1,
        route: SccpNetworkV1,
        initial: &SccpLcInitialStateV1,
    ) -> Self {
        let mut replay = Self::empty(profiles, route);
        replay.state.install(replay.network(), initial);
        replay
            .set_ids
            .extend(initial.sets.iter().map(|set| set.set_id));
        replay.checkpoints.extend(
            initial
                .checkpoints
                .iter()
                .map(|checkpoint| checkpoint.data.source_height),
        );
        replay
    }

    fn empty(profiles: &SccpChainProfilesV1, route: SccpNetworkV1) -> Self {
        Self {
            profiles: *profiles,
            route,
            state: SccpLcMemoryStateV1::new(),
            set_ids: BTreeSet::new(),
            checkpoints: BTreeSet::new(),
        }
    }

    /// The source chain whose light client this replays.
    #[must_use]
    pub const fn network(&self) -> SccpNetworkV1 {
        self.route.source_chain()
    }

    /// The replayed storage.
    #[must_use]
    pub const fn state(&self) -> &SccpLcMemoryStateV1 {
        &self.state
    }

    /// Apply an accepted advance's delta.
    pub fn apply(&mut self, delta: &SccpLcDeltaV1) {
        self.state.apply(self.network(), delta);
        self.set_ids
            .extend(delta.new_sets.iter().map(|set| set.set_id));
        self.checkpoints.extend(
            delta
                .checkpoints
                .iter()
                .map(|checkpoint| checkpoint.data.source_height),
        );
    }

    /// Record the checkpoints of an accepted proof.
    pub fn record_checkpoints(&mut self, checkpoints: &[SccpLcCheckpointV1]) {
        self.state.record_checkpoints(self.network(), checkpoints);
        self.checkpoints.extend(
            checkpoints
                .iter()
                .map(|checkpoint| checkpoint.data.source_height),
        );
    }

    /// Verify `advance` at Taira time `taira_now_ms` and apply it.
    ///
    /// # Errors
    ///
    /// The verifier's rejection.
    pub fn advance(
        &mut self,
        advance: &SccpLcAdvanceBytesV1,
        taira_now_ms: u64,
    ) -> Result<SccpLcDeltaV1, SccpLcError> {
        let delta = light_client::apply_advance_with_profiles(
            &self.profiles,
            &self.state,
            self.network(),
            advance,
            taira_now_ms,
        )?;
        self.apply(&delta);
        Ok(delta)
    }

    /// Apply `evidence`'s backfills to a copy of the replay in order, then verify its proof, all
    /// at Taira time `taira_now_ms`, as Taira executes the submissions.
    ///
    /// # Errors
    ///
    /// The verifier's first rejection.
    pub fn verify_evidence(
        &self,
        evidence: &SourceEvidenceV1,
        taira_now_ms: u64,
    ) -> Result<SccpVerifiedProofV1, SccpLcError> {
        let mut replay = self.clone();
        for backfill in &evidence.backfills {
            replay.advance(backfill, taira_now_ms)?;
        }
        light_client::verify_proof_with_profiles(
            &self.profiles,
            &replay.state,
            self.route,
            &evidence.proof,
            taira_now_ms,
        )
    }

    /// The stored sets that verifying `advances` in order and then `evidence` reads, all at
    /// Taira time `taira_now_ms`. A record of the claim needs no others to be replayed, while
    /// a light client can retain thousands.
    ///
    /// # Errors
    ///
    /// The verifier's first rejection.
    pub fn sets_read_by<'a>(
        &self,
        advances: impl IntoIterator<Item = &'a SccpLcAdvanceBytesV1>,
        evidence: &'a SourceEvidenceV1,
        taira_now_ms: u64,
    ) -> Result<Vec<SccpLcConsensusSetV1>, SccpLcError> {
        let read = RefCell::new(BTreeSet::new());
        let mut replay = self.clone();
        for advance in advances.into_iter().chain(&evidence.backfills) {
            let delta = light_client::apply_advance_with_profiles(
                &self.profiles,
                &SetReads {
                    state: &replay.state,
                    read: &read,
                },
                self.network(),
                advance,
                taira_now_ms,
            )?;
            replay.apply(&delta);
        }
        light_client::verify_proof_with_profiles(
            &self.profiles,
            &SetReads {
                state: &replay.state,
                read: &read,
            },
            self.route,
            &evidence.proof,
            taira_now_ms,
        )?;
        // Sets learned on the way are part of `advances`, not of this stored light client.
        Ok(read
            .into_inner()
            .into_iter()
            .filter_map(|set_id| self.stored_set(set_id))
            .collect())
    }

    /// An owned copy for a detached record. The verifier itself borrows the stored bytes.
    fn stored_set(&self, set_id: u64) -> Option<SccpLcConsensusSetV1> {
        self.state
            .consensus_set(self.network(), set_id)
            .map(|set| SccpLcConsensusSetV1 {
                set_id: set.set_id,
                valid_from_source_height: set.valid_from_source_height,
                superseded_at_source_ms: set.superseded_at_source_ms,
                set_bytes: set.set_bytes.to_vec(),
            })
    }
}

/// A replayed light client that notes which sets a verification asks for.
struct SetReads<'a> {
    state: &'a SccpLcMemoryStateV1,
    read: &'a RefCell<BTreeSet<u64>>,
}

impl SccpLcStateView for SetReads<'_> {
    fn light_client(&self, network: SccpNetworkV1) -> Option<SccpLightClientV1> {
        self.state.light_client(network)
    }

    fn consensus_set(
        &self,
        network: SccpNetworkV1,
        set_id: u64,
    ) -> Option<SccpLcConsensusSetRefV1<'_>> {
        self.read.borrow_mut().insert(set_id);
        self.state.consensus_set(network, set_id)
    }

    fn checkpoint(&self, network: SccpNetworkV1, source_height: u64) -> Option<SccpLcCheckpointV1> {
        self.state.checkpoint(network, source_height)
    }

    fn attesting(&self) -> Option<iroha_sccp::light_client::solana::SccpLcAttestingV1<'_>> {
        self.state.attesting()
    }
}

impl TairaLightClientView for LightClientReplayV1 {
    fn light_client(&self) -> Result<SccpLightClientV1, BuildError> {
        self.state.light_client(self.network()).ok_or_else(|| {
            BuildError::Unavailable(format!(
                "no {} light client is installed",
                self.network().profile_key()
            ))
        })
    }

    fn sets(&self) -> Result<Vec<SccpLcConsensusSetV1>, BuildError> {
        Ok(self
            .set_ids
            .iter()
            .filter_map(|set_id| self.stored_set(*set_id))
            .collect())
    }

    fn checkpoint_covering(
        &self,
        source_height: u64,
    ) -> Result<Option<SccpLcCheckpointV1>, BuildError> {
        Ok(self
            .checkpoints
            .range(source_height..)
            .find_map(|height| self.state.checkpoint(self.network(), *height)))
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::sccp::light_client::{
        SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1, SccpLcHeadV1, SccpLcPointV1,
    };
    use iroha_sccp::light_client::{ethereum::EthereumHeaderSegmentV1, proof::SccpLcSegmentV1};

    use super::*;

    #[test]
    fn budgets_take_the_lower_byte_bound() {
        let params = SccpLightClientParamsV1::defaults_for(SccpNetworkV1::EthereumMainnet)
            .expect("external network");
        let budget = AdvanceBudgetV1::for_params(&params, 262_144);
        assert_eq!(budget.max_items, 16);
        assert_eq!(budget.max_bytes, 262_144);
        let wide = AdvanceBudgetV1::for_params(&params, usize::MAX);
        assert_eq!(wide.max_bytes, 1_048_576);
    }

    fn segment_frame(headers: Vec<Vec<u8>>) -> SccpLcAdvanceV1 {
        SccpLcAdvanceV1::Backfill {
            segment: SccpLcSegmentV1::Ethereum(EthereumHeaderSegmentV1 { headers }),
        }
    }

    #[test]
    fn advances_keep_the_longest_prefix_that_fits() {
        let items: Vec<Vec<u8>> = (0..10_u8).map(|byte| vec![byte; 1_000]).collect();
        let frame_len = |count: usize| {
            segment_frame(items[..count].to_vec())
                .to_bytes()
                .expect("frame")
                .len()
        };
        let budget = AdvanceBudgetV1 {
            max_items: 16,
            max_bytes: frame_len(4),
            partial: true,
        };
        let fitted = fit_advance(items.clone(), budget, segment_frame).expect("fits");
        assert_eq!(fitted.len(), frame_len(4));
        let capped = AdvanceBudgetV1 {
            max_items: 2,
            max_bytes: usize::MAX,
            partial: true,
        };
        assert_eq!(
            fit_advance(items.clone(), capped, segment_frame).expect("fits"),
            segment_frame(items[..2].to_vec())
                .to_bytes()
                .expect("frame")
        );
        let tiny = AdvanceBudgetV1 {
            max_items: 16,
            max_bytes: frame_len(1) - 1,
            partial: true,
        };
        assert!(matches!(
            fit_advance(items, tiny, segment_frame),
            Err(BuildError::NotServed(_))
        ));
        assert!(matches!(
            fit_advance(Vec::<Vec<u8>>::new(), capped, segment_frame),
            Err(BuildError::NotServed(_))
        ));
    }

    #[test]
    fn only_endpoint_failures_are_tried_at_another_source() {
        let json_rpc = |code| {
            BuildError::from(RpcError::JsonRpc {
                endpoint: "e".into(),
                code,
                message: String::new(),
                data: None,
            })
        };
        let root = BuildError::from(RpcError::Inconsistent {
            detail: "root".into(),
        });
        assert!(matches!(&root, BuildError::Inconsistent(detail) if detail == "root"));
        for (error, retried) in [
            (root, true),
            (BuildError::Json("x".into()), true),
            (BuildError::NotServed("x".into()), true),
            (BuildError::UpToDate("x".into()), true),
            (BuildError::Unavailable("x".into()), false),
            // One endpoint answers with a refusal. A failover error ends a request only after
            // every endpoint was asked.
            (json_rpc(-32000), true),
            (json_rpc(-32601), false),
            (
                BuildError::Rpc(RpcError::Exhausted {
                    failures: Vec::new(),
                }),
                false,
            ),
            (
                BuildError::Lite(LiteClientError::Exhausted {
                    failures: Vec::new(),
                }),
                false,
            ),
        ] {
            assert_eq!(error.another_source_may_help(), retried, "{error}");
        }
    }

    #[test]
    fn an_event_that_cannot_be_anchored_names_every_reason_and_is_asked_elsewhere() {
        let mut failures = Failures::default();
        failures.state("no checkpoint".into());
        failures.build("history", &BuildError::Unavailable("window".into()));
        let error = failures.into_error();
        assert!(
            matches!(&error, BuildError::NotServed(detail)
                if detail == "no checkpoint; history: unavailable: window"),
            "{error}"
        );
    }

    #[test]
    fn backfill_plans_stop_within_reach_of_the_event() {
        // Within reach: no segment.
        assert_eq!(
            plan_backfill(1_000, 1_256, 256, 256).expect("plan"),
            BackfillPlanV1 {
                segments: Vec::new(),
                anchor: 1_256,
            }
        );
        // One block beyond reach: one segment of 256 headers, then a two-header chain.
        assert_eq!(
            plan_backfill(1_000, 1_257, 256, 256).expect("plan"),
            BackfillPlanV1 {
                segments: vec![(1_002, 1_257)],
                anchor: 1_002,
            }
        );
        // 8 192 blocks: 32 segments.
        let plan = plan_backfill(10_000, 18_192, 256, 256).expect("plan");
        assert_eq!(plan.segments.len(), 32);
        assert!(plan.anchor - 10_000 <= 256);
        assert_eq!(plan.segments[0].1, 18_192);
        for pair in plan.segments.windows(2) {
            assert_eq!(
                pair[1].1, pair[0].0,
                "each segment ends at the last checkpoint"
            );
        }
        // A segment never starts below the event.
        assert_eq!(
            plan_backfill(1_000, 1_300, 0, 256).expect("plan"),
            BackfillPlanV1 {
                segments: vec![(1_045, 1_300), (1_000, 1_045)],
                anchor: 1_000,
            }
        );
        assert!(matches!(
            plan_backfill(10, 5, 256, 256),
            Err(BuildError::Inconsistent(_))
        ));
        assert!(matches!(
            plan_backfill(0, 5, 0, 1),
            Err(BuildError::Inconsistent(_))
        ));
        let Err(BuildError::NotServed(reason)) = plan_backfill(0, 255 * 65 + 256, 256, 256) else {
            panic!("an oversized plan must request an earlier verified backfill");
        };
        assert!(reason.contains("--first-height 16576 --checkpoint-height 16831"));
        assert_eq!(
            plan_backfill(0, 255 * 64 + 256, 256, 256)
                .expect("plan")
                .segments
                .len(),
            MAX_BACKFILL_SEGMENTS
        );
    }

    #[test]
    fn freshness_keeps_a_margin() {
        let ws = 1_000_000;
        assert!(fresh_with_margin(None, ws, u64::MAX));
        let expiry = 10_000_000;
        let edge = expiry + ws - FRESHNESS_MARGIN_MS;
        assert!(fresh_with_margin(Some(expiry), ws, edge - 1));
        assert!(!fresh_with_margin(Some(expiry), ws, edge));
    }

    fn checkpoint(source_height: u64) -> SccpLcCheckpointV1 {
        SccpLcCheckpointV1 {
            data: SccpLcCheckpointDataV1 {
                source_height,
                block_hash: [1; 32],
                state_root: None,
                receipts_or_tx_root: [2; 32],
                source_time_ms: source_height,
            },
            recorded_at_taira_ms: 0,
            origin: SccpLcCheckpointOriginV1::Advance,
        }
    }

    #[test]
    fn replays_answer_covering_checkpoints_and_sets() {
        let network = SccpNetworkV1::BscMainnet;
        let params = SccpLightClientParamsV1::defaults_for(network).expect("external network");
        let head = SccpLcHeadV1 {
            latest_set_id: 7,
            latest_finalized: SccpLcPointV1 {
                source_height: 900,
                block_hash: [1; 32],
                source_time_ms: 900,
            },
            last_progress_taira_ms: 0,
        };
        let light_client = SccpLightClientV1 {
            params,
            head,
            frozen: None,
            state_hash: [0; 32],
        };
        let set = SccpLcConsensusSetV1 {
            set_id: 7,
            valid_from_source_height: 1,
            superseded_at_source_ms: None,
            set_bytes: vec![1],
        };
        let mut replay = LightClientReplayV1::new(
            iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
            network,
            light_client,
            vec![set.clone()],
            vec![checkpoint(500), checkpoint(900)],
        );
        assert_eq!(replay.network(), network);
        assert_eq!(replay.light_client().expect("installed").head, head);
        assert_eq!(replay.sets().expect("sets"), vec![set]);
        let covering = |replay: &LightClientReplayV1, height| {
            replay
                .checkpoint_covering(height)
                .expect("read")
                .map(|checkpoint| checkpoint.data.source_height)
        };
        assert_eq!(covering(&replay, 100), Some(500));
        assert_eq!(covering(&replay, 500), Some(500));
        assert_eq!(covering(&replay, 501), Some(900));
        assert_eq!(covering(&replay, 901), None);
        replay.record_checkpoints(&[checkpoint(700)]);
        assert_eq!(covering(&replay, 501), Some(700));
        assert!(
            replay
                .state()
                .checkpoint(network, 700)
                .is_some_and(|stored| stored.data.source_height == 700)
        );
        assert!(
            LightClientReplayV1::new(
                iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
                SccpNetworkV1::TonMainnet,
                light_client,
                Vec::new(),
                Vec::new()
            )
            .light_client()
            .is_ok()
        );
    }
}
