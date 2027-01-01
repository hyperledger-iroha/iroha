//! Read-only destination comparison against independently selected original native state.
//!
//! RPC observations are discovery data. Only a verified original-generation signature and
//! an E1–E4 mismatch become an evidence candidate; suggested Parliament actions are unsigned.

use super::{blocking, evidence, origin, solana::SolanaCursor};
use crate::{Run, RunContext};
use eyre::{Result, ensure, eyre};
use iroha::data_model::{
    bridge::SccpNetworkV1,
    isi::sccp::SubmitSccpForgeryEvidenceV1,
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1},
        governance::{SccpGovernanceActionV1, SccpRouteRevisionActionV1},
        registry::SccpRouteRevisionV1,
    },
};
use iroha_sccp::light_client::proof::SccpRotationObservationV1;
use iroha_sccp::v1::{
    committee::CommitteeStateV1,
    evm_abi::PauseViewV1,
    finality::{SccpFinalityHeaderV1, checkpoint_id},
    proof::DestinationV1,
};
use iroha_sccp_rpc::evm::DestinationReceiptCursor;
use std::{collections::BTreeMap, num::NonZeroU64};

const WARNING_MS: u64 = 3 * 24 * 60 * 60 * 1000;

/// One bounded monitor pass. Repeat with the printed cursors to scan retained event history.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Independently selected original native authority and complete certified World cut.
    #[command(flatten)]
    origin: origin::OriginArgs,
    /// Restrict configured pinned deployments to one external network.
    #[arg(long)]
    network: Option<String>,
    /// Restrict to one revision; requires network.
    #[arg(long, requires = "network")]
    revision: Option<NonZeroU64>,
    /// EVM `next_evm` string (exclusive `BLOCK:LOG_INDEX` or receipt continuation).
    #[arg(long, requires = "revision", conflicts_with = "ton_cursor")]
    evm_cursor: Option<String>,
    /// Next older TON transaction cursor LT:HASH; requires one exact revision.
    #[arg(long, requires = "revision", conflicts_with = "evm_cursor")]
    ton_cursor: Option<String>,
    /// Last Solana transaction of the previous pass (`next_solana`); requires one exact revision.
    #[arg(long, requires = "revision", conflicts_with_all = ["evm_cursor", "ton_cursor"])]
    solana_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EvmCursor {
    pub block: u64,
    pub log_index: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvmResume {
    Log(EvmCursor),
    Receipt {
        cursor: DestinationReceiptCursor,
        // A formerly readable event range can require receipt paging when
        // resumed. Keep its exclusive position until we see that certificate.
        recheck: Option<u64>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TonCursor {
    pub lt: u64,
    pub hash: [u8; 32],
}

// Print complete flag arguments. In particular the EVM end-of-range sentinel
// and TON logical times can lose precision as JSON numbers.
impl EvmResume {
    pub fn range_end(block: u64) -> Self {
        Self::Log(EvmCursor {
            block,
            log_index: u64::MAX,
        })
    }

    pub fn position(self) -> Option<EvmCursor> {
        match self {
            Self::Log(position) => Some(position),
            Self::Receipt { cursor, recheck } => recheck.map(|log_index| EvmCursor {
                block: cursor.block,
                log_index,
            }),
        }
    }

    fn argument(self) -> String {
        match self {
            Self::Log(position) => format!("{}:{}", position.block, position.log_index),
            Self::Receipt {
                cursor,
                recheck: None,
            } => cursor.to_string(),
            Self::Receipt {
                cursor,
                recheck: Some(index),
            } => format!("{cursor}:recheck:{index}"),
        }
    }
}

impl TonCursor {
    fn argument(self) -> String {
        format!("{}:{}", self.lt, hex::encode(self.hash))
    }
}

pub struct Observation {
    pub network: [u8; 32],
    pub instance: [u8; 32],
    pub committee: CommitteeStateV1,
    pub checkpoints: BTreeMap<u64, [u8; 32]>,
    pub now_ms: u64,
    pub pause: PauseViewV1,
}
#[derive(Default)]
pub struct Discovery {
    pub certificates: Vec<SubmitSccpForgeryEvidenceV1>,
    // Oldest first, including cached installations with no new certificate event.
    pub rotations: Vec<SccpRotationObservationV1>,
    // Only check an endpoint when the page actually spans it.
    pub includes_deployment: bool,
    pub includes_tip: bool,
    pub next_evm: Option<EvmResume>,
    pub next_ton: Option<TonCursor>,
    pub ton_history_complete: bool,
    pub next_solana: Option<SolanaCursor>,
    pub solana_history_complete: bool,
}

#[derive(norito::json::JsonSerialize)]
struct Report {
    network: SccpNetworkV1,
    revision: u32,
    original_height: u64,
    observation: Option<Observed>,
    warnings: Vec<String>,
    candidates: Vec<evidence::Candidate>,
    suggested_action: Option<SccpGovernanceActionV1>,
    // An idle EVM pass can return the same cursor as a failed pass. Completion
    // only describes this bounded inspection, independent of any divergence.
    page_inspection_complete: bool,
    next_evm: Option<String>,
    next_ton: Option<String>,
    next_solana: Option<String>,
    // RPC observations compared to original native results, never source proofs.
    observed_rotation_pairs_matching_native_history: Option<usize>,
    // Reaching the oldest transaction from a supplied cursor says nothing about
    // omitted newer history or the completeness of Parliament's review.
    ton_history_end_reached: bool,
    solana_history_end_reached: bool,
}

impl Report {
    fn new(
        network: SccpNetworkV1,
        revision: u32,
        original_height: u64,
        after_evm: Option<EvmResume>,
        after_ton: Option<TonCursor>,
    ) -> Self {
        Self {
            network,
            revision,
            original_height,
            observation: None,
            warnings: Vec::new(),
            candidates: Vec::new(),
            suggested_action: None,
            page_inspection_complete: false,
            // Transport or parsing can fail before certificate inspection.
            next_evm: after_evm.map(EvmResume::argument),
            next_ton: after_ton.map(TonCursor::argument),
            observed_rotation_pairs_matching_native_history: None,
            ton_history_end_reached: false,
            next_solana: None,
            solana_history_end_reached: false,
        }
    }

    // A failed inspection must not hide other evidence on the same page.
    fn inspect_certificates(
        &mut self,
        discovery: &mut Discovery,
        mut inspect: impl FnMut(SubmitSccpForgeryEvidenceV1) -> Result<Option<evidence::Candidate>>,
    ) -> bool {
        let mut verified = true;
        for certificate in discovery.certificates.drain(..) {
            match inspect(certificate) {
                Ok(Some(candidate)) => self.candidates.push(candidate),
                Ok(None) => {}
                Err(error) => {
                    verified = false;
                    self.warnings.push(format!(
                        "Published certificate refused before evidence authority; retain discovery cursor for retry: {error}"
                    ));
                }
            }
        }
        verified
    }

    // Publish a new position only after every page check has succeeded. Preserve
    // independently verified evidence even when a subsequent comparison fails.
    fn finish_page(&mut self, page: Result<Option<Discovery>>) {
        self.page_inspection_complete = matches!(&page, Ok(Some(_)));
        match page {
            Ok(Some(discovery)) => {
                self.next_evm = discovery.next_evm.map(EvmResume::argument);
                self.next_ton = discovery.next_ton.map(TonCursor::argument);
                self.ton_history_end_reached = discovery.ton_history_complete;
                self.next_solana = discovery.next_solana.map(|cursor| cursor.to_string());
                self.solana_history_end_reached = discovery.solana_history_complete;
            }
            Ok(None) => {}
            Err(error) => self
                .warnings
                .push(format!("Observation unavailable: {error}")),
        }
    }
}

#[derive(norito::json::JsonSerialize)]
struct Observed {
    generation: u64,
    committee_root: [u8; 32],
    start_height: u64,
    high: u64,
    until_ms: u64,
    default_send_until_ms: Option<u64>,
    equivocated: bool,
    destination_time_ms: u64,
    checkpoint_headers: BTreeMap<u64, [u8; 32]>,
    control_nonce: u64,
    parliament_paused: bool,
    fast_pause_until_ms: u64,
    effective_pause: bool,
}

fn evm_cursor(text: &str) -> Result<EvmResume> {
    if text.starts_with("receipt:") {
        let (position, recheck) = match text.split_once(":recheck:") {
            Some((position, value)) => {
                let index = decimal(value)?;
                ensure!(
                    index != u64::MAX && value == index.to_string(),
                    "invalid EVM certificate index"
                );
                (position, Some(index))
            }
            None => (text, None),
        };
        let cursor: DestinationReceiptCursor = position.parse()?;
        ensure!(
            recheck.is_none_or(|index| index >= cursor.next_log_index()),
            "receipt cursor passed the required certificate"
        );
        return Ok(EvmResume::Receipt { cursor, recheck });
    }
    let (block, index) = text
        .split_once(':')
        .ok_or_else(|| eyre!("expected BLOCK:LOG_INDEX or a receipt continuation"))?;
    Ok(EvmResume::Log(EvmCursor {
        block: decimal(block)?,
        log_index: decimal(index)?,
    }))
}
fn ton_cursor(text: &str) -> Result<TonCursor> {
    let (lt, hash) = text
        .split_once(':')
        .ok_or_else(|| eyre!("TON cursor is LT:HASH"))?;
    let lt = decimal(lt)?;
    ensure!(lt != 0, "TON transaction logical time must be positive");
    let hash = super::parse_word(hash)?;
    ensure!(hash != [0; 32], "TON transaction hash must be present");
    Ok(TonCursor { lt, hash })
}
fn decimal(text: &str) -> Result<u64> {
    ensure!(
        !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()),
        "cursor integer must be decimal"
    );
    Ok(text.parse()?)
}
fn expiry_warning(until_ms: u64, now_ms: u64) -> bool {
    now_ms >= until_ms.saturating_sub(WARNING_MS)
}
fn send_warning(send_until_ms: Option<u64>, now_ms: u64) -> Option<&'static str> {
    match send_until_ms {
        Some(last) if !expiry_warning(last, now_ms) => None,
        Some(last) if now_ms <= last => Some(
            "Default wallet sends have at most three days of trust remaining. Run committee-sync before the send deadline.",
        ),
        _ => Some(
            "The destination deadline no longer covers a default wallet send. Check committee-sync before recording.",
        ),
    }
}

// The caller checks every observed checkpoint against the original authenticated cut.
// A pin has no installing handoff. A rotated committee must supply one even when its
// high-water mark is still the height of that handoff.
fn observes_installation(revision: &SccpRouteRevisionV1, observed: &Observation) -> bool {
    let pin = revision.initial_committee;
    let current = observed.committee;
    let start_height = current.start;
    if current.generation == pin.generation {
        return current.root == pin.committee_root && start_height == pin.start_height;
    }
    current.generation > pin.generation
        && start_height > pin.start_height
        && observed.checkpoints.contains_key(&(start_height - 1))
}

// A bounded discovery page cannot establish a clean history, even if its last
// event and every observed checkpoint agree with the authenticated native cut.
// Only Parliament can review all earlier effects and attest release.
fn recommendation(
    network: SccpNetworkV1,
    revision: &SccpRouteRevisionV1,
    maximum: Option<u64>,
    matches_original: bool,
) -> Option<SccpGovernanceActionV1> {
    if matches_original || !revision.forgery_held(maximum) || revision.quarantine.is_some() {
        return None;
    }
    Some(SccpGovernanceActionV1::QuarantineSccpRevision(
        SccpRouteRevisionActionV1 {
            network,
            revision: revision.revision,
        },
    ))
}

fn progress_matches(
    revision: &SccpRouteRevisionV1,
    maximum: Option<u64>,
    observed: &Observation,
    progress: Option<origin::VerifiedProgress>,
) -> bool {
    let Some(progress) = progress else {
        return false;
    };
    if !observes_installation(revision, observed) {
        return false;
    }
    let current = observed.committee;
    match (
        revision.destination_frozen,
        current.is_live(observed.now_ms),
    ) {
        (true, false) => progress.frozen_void,
        (false, true) => progress.rotation.is_some_and(|pin| {
            pin.is_well_formed()
                && maximum.is_some_and(|held| pin.generation > held)
                && pin.generation > revision.initial_committee.generation
                && pin
                    == SccpCommitteePinV1 {
                        generation: current.generation,
                        committee_root: current.root,
                        start_height: current.start,
                        until_ms: current.until_ms,
                    }
        }),
        _ => false,
    }
}

fn checkpoint_matches(
    header: &SccpFinalityHeaderV1,
    observed: [u8; 32],
    installing: Option<&CommitteeStateV1>,
) -> bool {
    header.is_active()
        && checkpoint_id(header.as_bytes()) == observed
        && installing.is_none_or(|current| {
            header.is_rotation()
                && header.height().checked_add(1) == Some(current.start)
                && header.generation().checked_add(1) == Some(current.generation)
                && header.next_committee_root() == current.root
        })
}

// Compare only the contiguous installations visible in this bounded page. Either
// end can be partial. A gap inside the page, or an unavailable native decision,
// must not advance a retry cursor or establish deployment progress.
fn check_installations(
    page: &Discovery,
    initial: SccpCommitteePinV1,
    current: &CommitteeStateV1,
    destination_time_ms: u64,
    mut original: impl FnMut(u64) -> Result<SccpFinalityHeaderV1>,
) -> Result<()> {
    // Only a latch can clear a deadline. A page from a later RPC read must
    // not smuggle an installation past the observed destination cut.
    ensure!(
        current.equivocated == (current.until_ms == 0),
        "destination latch conflicts with its committee deadline"
    );
    let start_height = current.start;
    let matches_current = |pin: &SccpCommitteePinV1| {
        (current.generation, current.root, start_height)
            == (pin.generation, pin.committee_root, pin.start_height)
            && (current.equivocated || current.until_ms == pin.until_ms)
    };
    ensure!(
        matches_current(&initial)
            || (current.generation > initial.generation && start_height > initial.start_height),
        "observed committee predates or conflicts with the deployment pin"
    );
    let pairs = &page.rotations;
    if page.includes_deployment
        && let Some(first) = pairs.first()
    {
        ensure!(
            initial.generation.checked_add(1) == Some(first.installed.generation),
            "missing first deployment rotation"
        );
    }
    if page.includes_tip {
        if let Some(last) = pairs.last() {
            ensure!(
                last.installed.generation == current.generation,
                "missing latest deployment rotation"
            );
        } else if page.includes_deployment {
            ensure!(
                current.generation == initial.generation,
                "rotated committee has no installation history"
            );
        }
    }
    let mut previous: Option<&SccpRotationObservationV1> = None;
    for pair in pairs {
        let pin = pair.installed;
        ensure!(
            pair.source_time_ms <= destination_time_ms
                && pin.generation > initial.generation
                && pin.start_height > initial.start_height
                && ((pin.generation < current.generation && pin.start_height < start_height)
                    || matches_current(&pin)),
            "rotation outside the observed deployment history"
        );
        if let Some(prior) = previous {
            ensure!(
                prior.installed.generation.checked_add(1) == Some(pin.generation)
                    && prior.installed.start_height < pin.start_height
                    && prior.source_time_ms <= pair.source_time_ms
                    && prior.installed.until_ms >= pair.source_time_ms,
                "missing, reordered or expired installation before generation {}",
                pin.generation
            );
        }
        let header = original(pin.start_height - 1)?;
        ensure!(
            pair.matches_handoff(&header)
                && (header.generation() != initial.generation
                    || (header.committee_root() == initial.committee_root
                        && pair.source_time_ms <= initial.until_ms))
                && previous
                    .is_none_or(|prior| prior.installed.committee_root == header.committee_root()),
            "checkpoint/rotation pair differs from original native handoff at height {}",
            pin.start_height - 1
        );
        previous = Some(pair);
    }
    Ok(())
}

impl Run for Args {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client = blocking(context)?;
        let original = origin::authenticate_origin(context, &client, &self.origin)?;
        let capabilities = client.sccp().capabilities()?;
        let maximum = original.forgery_max(&capabilities)?;
        let parameters = original.parameters(&capabilities)?;
        let config = context.sccp_config()?;
        let selected_network = self
            .network
            .as_deref()
            .map(super::parse_network)
            .transpose()?;
        let selected_revision = self
            .revision
            .map(|value| u32::try_from(value.get()))
            .transpose()?;
        let after_evm = self.evm_cursor.as_deref().map(evm_cursor).transpose()?;
        let after_ton = self.ton_cursor.as_deref().map(ton_cursor).transpose()?;
        let after_solana: Option<SolanaCursor> =
            self.solana_cursor.as_deref().map(str::parse).transpose()?;
        ensure!(
            after_evm.is_none() || selected_network.is_some_and(SccpNetworkV1::is_evm),
            "EVM cursor requires an explicit EVM network"
        );
        ensure!(
            after_ton.is_none() || selected_network.is_some_and(SccpNetworkV1::is_ton),
            "TON cursor requires an explicit TON network"
        );
        ensure!(
            after_solana.is_none() || selected_network == Some(SccpNetworkV1::SolanaMainnet),
            "Solana cursor requires an explicit Solana network"
        );
        let pins = config
            .deployments
            .get(&context.config().network_id)
            .ok_or_else(|| eyre!("no deployments pinned for the configured network"))?;
        let selected: Vec<_> = pins
            .iter()
            .filter(|(network, _)| selected_network.is_none_or(|selected| selected == **network))
            .flat_map(|(network, revisions)| {
                revisions
                    .iter()
                    .filter(move |(revision, _)| {
                        selected_revision.is_none_or(|selected| selected == **revision)
                    })
                    .map(move |(revision, deployment)| (*network, *revision, *deployment))
            })
            .take(65)
            .collect();
        ensure!(
            !selected.is_empty() && selected.len() <= 64,
            "monitor requires 1..=64 pinned deployments; narrow --network/--revision"
        );
        let registry = client.sccp().registry()?;
        let mut reports = Vec::with_capacity(selected.len());
        for (network, number, pinned) in selected {
            // Keep a missing or changed pin local to its deployment. Otherwise
            // one unavailable route would discard earlier verified evidence.
            let mut report = Report::new(network, number, original.height(), after_evm, after_ton);
            report.next_solana = after_solana.map(|cursor| cursor.to_string());
            let result = (|| -> Result<Option<Discovery>> {
                let route = registry
                    .iter()
                    .find(|route| route.network == network)
                    .ok_or_else(|| eyre!("pinned route is absent"))?;
                original.verify_route(network, route)?;
                let revision = route
                    .revisions
                    .get(&number)
                    .ok_or_else(|| eyre!("pinned revision is absent"))?;
                ensure!(
                    revision.deployment == pinned,
                    "registered deployment differs from the configured pin"
                );
                let destination = DestinationV1 {
                    network,
                    route_revision: number,
                    destination_word: revision.destination_word,
                };
                let mut discovery = Discovery::default();
                let (observed, page_result) = match pinned {
                    SccpDeploymentV1::Evm(deployment) => {
                        let reader = super::evm::EvmDestination::monitor_connect(
                            &config,
                            network,
                            deployment.address,
                            destination,
                            deployment.runtime_code_hash,
                        )?;
                        (
                            reader.monitor_observe_with_pin(Some(
                                revision.initial_committee.generation,
                            ))?,
                            reader.monitor_certificates(after_evm, &mut discovery),
                        )
                    }
                    SccpDeploymentV1::Ton(deployment) => {
                        let reader = super::ton::TonDestination::monitor_connect(
                            &config,
                            &deployment,
                            destination,
                        )?;
                        (
                            reader.monitor_observe()?,
                            reader.monitor_certificates(after_ton, &mut discovery),
                        )
                    }
                    SccpDeploymentV1::Solana(deployment) => {
                        let reader = super::solana::SolanaDestination::connect(
                            &config,
                            "",
                            &deployment,
                            destination,
                        )?;
                        (
                            reader.monitor_observe(Some(revision.initial_committee.generation))?,
                            reader.monitor_certificates(after_solana, &mut discovery),
                        )
                    }
                };
                ensure!(
                    observed.network == original.network && observed.instance == original.instance,
                    "destination identity differs from the selected original native root"
                );
                // A forged handoff can install a successor absent from the original
                // cut. Inspect the outgoing signatures before looking up that successor.
                let certificates_verified = report
                    .inspect_certificates(&mut discovery, |certificate| {
                        evidence::inspect(&client, &original, certificate)
                    });
                if !report.candidates.is_empty() {
                    report.suggested_action = recommendation(network, revision, maximum, false);
                }
                // A missing pair or receipt does not invalidate an independently
                // verified signature, but it must stop the page and cursor.
                page_result?;
                let now_ms = observed.now_ms.max(super::wall_clock_ms());
                let default_send_until_ms =
                    parameters.default_send_until_ms(observed.committee.until_ms);
                if revision.activation.is_live()
                    && let Some(warning) = send_warning(default_send_until_ms, now_ms)
                {
                    report.warnings.push(warning.into());
                }
                if expiry_warning(observed.committee.until_ms, now_ms) {
                    report.warnings.push(
                        "Destination trust deadline is within three days or has expired".into(),
                    );
                }
                let native = original.verify_generation(
                    observed.committee.generation,
                    client.sccp().committee(observed.committee.generation)?,
                )?;
                let mut matches_original = observed.committee.root == native.committee_root
                    && observed.committee.start == native.start_height
                    && observed.committee.until_ms <= native.deadline_ms;
                if observed.committee.high > original.height()
                    || (observed.committee.high >= observed.committee.start
                        && !observed.checkpoints.contains_key(&observed.committee.high))
                    || observed
                        .committee
                        .high
                        .checked_add(1)
                        .is_none_or(|next| next < observed.committee.start)
                {
                    matches_original = false;
                    report.warnings.push(
                        "Destination high-water mark has no matching original checkpoint".into(),
                    );
                }
                if !matches_original {
                    report.warnings.push(
                        "Destination committee differs from its original native generation".into(),
                    );
                }
                ensure!(
                    observed.checkpoints.len() <= 64,
                    "destination checkpoint observation exceeds bound"
                );
                // Reopen the exact Global decision even when its outgoing generation
                // has been pruned. Neither the current root nor a new signature suffices.
                let original_header = |height| -> Result<SccpFinalityHeaderV1> {
                    ensure!(
                        height <= original.height(),
                        "checkpoint newer than the selected cut"
                    );
                    let proof = client.client().get_sumeragi_finality_proof(
                        NonZeroU64::new(height).ok_or_else(|| eyre!("zero checkpoint"))?,
                        iroha::data_model::block::consensus::SumeragiRootScope::Global,
                    )?;
                    let block = original.verify_retained_block(&proof)?;
                    let x = *block.certified_result().header();
                    ensure!(
                        block.height() == height
                            && x.height() == height
                            && x.network_id() == original.network,
                        "checkpoint response coordinates differ"
                    );
                    Ok(x)
                };
                for (&height, &header) in &observed.checkpoints {
                    let installing = (observed.committee.generation
                        > revision.initial_committee.generation
                        && height.checked_add(1) == Some(observed.committee.start))
                    .then_some(&observed.committee);
                    let matches = height <= original.height()
                        && checkpoint_matches(&original_header(height)?, header, installing);
                    if !matches {
                        matches_original = false;
                        report.warnings.push(format!("Checkpoint {height} differs from the selected original native cut; seek its published certificate"));
                    }
                }
                let nonce = revision
                    .next_control_nonce
                    .checked_sub(1)
                    .ok_or_else(|| eyre!("invalid original control nonce"))?;
                let expected_fast = if nonce == 0 {
                    0
                } else {
                    let controls = client.sccp().controls(network, number, nonce - 1, 1)?;
                    ensure!(
                        controls.network == network
                            && controls.revision == number
                            && controls.next_control_nonce == revision.next_control_nonce
                            && controls.controls.len() == 1
                            && controls.controls[0].control_nonce == nonce,
                        "latest control response differs from original revision"
                    );
                    original.verify_record_control(
                        network,
                        revision,
                        nonce,
                        &controls.controls[0].record,
                    )?;
                    controls.controls[0].record.fast_pause_until_ms
                };
                if observed.pause.control_nonce != nonce
                    || observed.pause.parliament_paused != revision.destination_paused
                    || observed.pause.fast_pause_until_ms != expected_fast
                {
                    report.warnings.push("Destination pause differs from the selected latest control; inspect and apply that control".into());
                }
                let page_verified = match check_installations(
                    &discovery,
                    revision.initial_committee,
                    &observed.committee,
                    observed.now_ms,
                    original_header,
                ) {
                    Ok(()) => {
                        report.observed_rotation_pairs_matching_native_history =
                            Some(discovery.rotations.len());
                        certificates_verified
                    }
                    Err(error) => {
                        report.warnings.push(format!(
                            "Cannot reconcile rotation history. Retain the discovery cursor and investigate: {error}"
                        ));
                        false
                    }
                };
                matches_original &= report.candidates.is_empty();
                let held = revision.forgery_held(maximum)
                    && revision.quarantine.is_none()
                    && matches_original;
                let live = observed.committee.is_live(observed.now_ms);
                let mut progress = None;
                if held && page_verified && live != revision.destination_frozen {
                    match super::reconcile::hold_row(&client, network, number)
                        .and_then(|row| original.verified_progress(
                            network, number, row.risk,
                            &client.sccp().light_client(network.source_chain())?.light_client,
                            &client.sccp().governance_revisions()?,
                        ))
                    {
                        Ok(proofs) => progress = Some(proofs),
                        Err(error) => report.warnings.push(format!(
                            "Cannot authenticate deployment progress at this cut. Hold remains in effect. {error}"
                        )),
                    }
                }
                report.suggested_action =
                    recommendation(network, revision, maximum, matches_original);
                if held {
                    let warning = if !page_verified {
                        "Finish verifying the published certificates and rotation history before seeking release."
                    } else if live && revision.destination_frozen {
                        "The destination appears live despite a proven frozen void. Investigate before seeking release."
                    } else if !live && !revision.destination_frozen {
                        "Prove a voidFrozen event from this deployment on Taira before requesting a release. A frozen deployment can void any unused nonce."
                    } else if progress.is_none() {
                        "Recheck the unfrozen light client and committed risk record against a fresh original cut before seeking release."
                    } else if live && maximum.is_some_and(|g| observed.committee.generation <= g) {
                        "The live committee has not cleared the retained forgery. Check committee-sync before seeking release."
                    } else if live
                        && progress
                            .and_then(|p| p.rotation)
                            .is_none_or(|pin| pin.generation < observed.committee.generation)
                    {
                        "Use iroha sccp reconcile prove-rotation with a finalized installation proof and the original native handoff. The hold remains until Parliament reviews history."
                    } else if live && !progress_matches(revision, maximum, &observed, progress) {
                        "The proven rotation does not match the observed installation and checkpoint. Investigate before seeking release."
                    } else if live {
                        "Parliament must review all certificates, handoffs, mints and pending obligations since the last clean review. The proven rotation establishes installation only."
                    } else if !progress.is_some_and(|p| p.frozen_void) {
                        "Re-prove a voidFrozen event from this deployment under the current light client before requesting a release."
                    } else if !progress_matches(revision, maximum, &observed, progress) {
                        "Missing the original pin or installing handoff. Check the historical rotation certificate and checkpoint events before seeking release."
                    } else {
                        "Review all certificates, installing handoffs and pending mints since the last clean review before attesting. A proven freeze alone cannot establish a clean history."
                    };
                    report.warnings.push(warning.into());
                }
                report.observation = Some(Observed {
                    generation: observed.committee.generation,
                    committee_root: observed.committee.root,
                    start_height: observed.committee.start,
                    high: observed.committee.high,
                    until_ms: observed.committee.until_ms,
                    default_send_until_ms,
                    equivocated: observed.committee.equivocated,
                    destination_time_ms: observed.now_ms,
                    checkpoint_headers: observed.checkpoints,
                    control_nonce: observed.pause.control_nonce,
                    parliament_paused: observed.pause.parliament_paused,
                    fast_pause_until_ms: observed.pause.fast_pause_until_ms,
                    effective_pause: observed.pause.effective,
                });
                Ok(page_verified.then_some(discovery))
            })();
            report.finish_page(result);
            reports.push(report);
        }
        context.print_data(&reports)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_page_requires_ordered_live_installations_and_original_native_headers() {
        use iroha_sccp::v1::finality::{FLAG_ACTIVE, FLAG_ROTATION, SccpFinalityHeaderFieldsV1};
        let initial = SccpCommitteePinV1 {
            generation: 1,
            committee_root: [1; 32],
            start_height: 1,
            until_ms: 10_000,
        };
        let header = |generation: u64| {
            SccpFinalityHeaderV1::from_fields(&SccpFinalityHeaderFieldsV1 {
                network_id: [7; 32],
                height: 100 * generation,
                timestamp_ms: generation * 10_000,
                flags: FLAG_ACTIVE | FLAG_ROTATION,
                generation,
                committee_root: [generation as u8; 32],
                next_committee_root: [(generation + 1) as u8; 32],
                validity_ms: 1_209_600_000,
                ..Default::default()
            })
            .unwrap()
        };
        let pairs = [1, 2, 3].map(|g| {
            let x = header(g);
            SccpRotationObservationV1 {
                installed: SccpCommitteePinV1 {
                    generation: g + 1,
                    start_height: x.height() + 1,
                    committee_root: x.next_committee_root(),
                    until_ms: x.timestamp_ms() + x.validity_ms(),
                },
                checkpoint_id: checkpoint_id(x.as_bytes()),
                source_time_ms: x.timestamp_ms(),
            }
        });
        let latest = pairs[2].installed;
        let now = pairs[2].source_time_ms;
        let current = CommitteeStateV1::from_pin(4, [4; 32], 301, latest.until_ms).unwrap();
        let original = |height| Ok(header(height / 100));
        let page = |pairs: &[SccpRotationObservationV1]| Discovery {
            rotations: pairs.to_vec(),
            ..Discovery::default()
        };
        let check = |pairs: &[SccpRotationObservationV1]| {
            check_installations(&page(pairs), initial, &current, now, original)
        };
        check(&pairs).unwrap();
        check(&pairs[1..]).unwrap(); // A partial page need not reach deployment.
        check(&pairs[..2]).unwrap();
        assert!(check(&[pairs[0], pairs[2]]).is_err());
        assert!(check(&[pairs[1], pairs[0]]).is_err());
        assert!(check(&[pairs[1], pairs[1]]).is_err());
        let complete = Discovery {
            includes_deployment: true,
            includes_tip: true,
            ..page(&pairs)
        };
        check_installations(&complete, initial, &current, now, original).unwrap();
        assert!(check_installations(&complete, initial, &current, now - 1, original).is_err());
        for partial in [&pairs[1..], &pairs[..2], &[]] {
            let missing = Discovery {
                includes_deployment: true,
                includes_tip: true,
                ..page(partial)
            };
            assert!(check_installations(&missing, initial, &current, now, original).is_err());
        }
        assert!(
            check_installations(&complete, initial, &current, now, |_| Err(eyre!("pruned")))
                .is_err()
        );
        assert!(check_installations(&complete, initial, &current, now, |_| Ok(header(1))).is_err());
        for field in 0..7 {
            let mut changed = pairs;
            match field {
                0 => changed[1].checkpoint_id[0] ^= 1,
                1 => changed[1].installed.committee_root[0] ^= 1,
                2 => changed[1].installed.start_height += 1,
                3 => changed[1].installed.until_ms -= 1,
                4 => changed[0].source_time_ms += 1, // expired initial pin
                5 => changed[1].source_time_ms = changed[0].installed.until_ms + 1,
                _ => changed[1].source_time_ms = 1,
            }
            assert!(check(&changed).is_err());
        }
        let stale = CommitteeStateV1 {
            generation: 3,
            ..current
        };
        assert!(check_installations(&complete, initial, &stale, now, original).is_err());
        let conflict = CommitteeStateV1 {
            root: [9; 32],
            ..current
        };
        assert!(check_installations(&complete, initial, &conflict, now, original).is_err());
        assert!(check_installations(&page(&[]), latest, &stale, now, original).is_err());
        let unrotated = |state| check_installations(&page(&[]), latest, &state, now, original);
        unrotated(current).unwrap();
        assert!(unrotated(conflict).is_err());
        let wrong_start = CommitteeStateV1 {
            start: current.start - 1,
            ..current
        };
        assert!(unrotated(wrong_start).is_err());
        assert!(check_installations(&complete, initial, &wrong_start, now, original).is_err());
        // A newer generation must advance the height even on a partial page.
        let same_start = CommitteeStateV1 {
            generation: current.generation + 1,
            ..current
        };
        assert!(unrotated(same_start).is_err());
        assert!(check_installations(&page(&pairs), initial, &same_start, now, original).is_err());
        let mut changed = current;
        changed.until_ms += 1;
        assert!(unrotated(changed).is_err());
        changed.equivocated = true;
        assert!(unrotated(changed).is_err());
        changed.until_ms = 0;
        unrotated(changed).unwrap();
        check_installations(&complete, initial, &changed, now, original).unwrap();
        changed.equivocated = false;
        assert!(unrotated(changed).is_err());
    }

    #[test]
    fn only_the_original_rotation_can_install_the_observed_committee() {
        use iroha_sccp::v1::finality::{FLAG_ACTIVE, FLAG_ROTATION, SccpFinalityHeaderFieldsV1};
        let fields = SccpFinalityHeaderFieldsV1 {
            network_id: [1; 32],
            height: 7200,
            timestamp_ms: 1_790_000_000_000,
            flags: FLAG_ACTIVE | FLAG_ROTATION,
            message_count: 2,
            sccp_root: [2; 32],
            history_size: 5,
            history_root: [3; 32],
            generation: 3,
            committee_root: [4; 32],
            validity_ms: 1_209_600_000,
            next_committee_root: [5; 32],
        };
        let header = SccpFinalityHeaderV1::from_fields(&fields).unwrap();
        let current = CommitteeStateV1::from_pin(4, [5; 32], 7201, 100).unwrap();
        let id = checkpoint_id(header.as_bytes());
        assert!(checkpoint_matches(&header, id, Some(&current)));
        assert!(checkpoint_matches(&header, id, None));
        assert!(!checkpoint_matches(&header, [0; 32], Some(&current)));
        for different in [
            CommitteeStateV1 {
                start: 7202,
                ..current
            },
            CommitteeStateV1 {
                generation: 5,
                ..current
            },
            CommitteeStateV1 {
                root: [6; 32],
                ..current
            },
        ] {
            assert!(!checkpoint_matches(&header, id, Some(&different)));
        }
    }

    #[test]
    fn matching_rotation_or_freeze_does_not_prove_clean_history_or_suggest_release() {
        use iroha::data_model::sccp::deployment::SccpEvmDeploymentV1;
        let network = SccpNetworkV1::EthereumMainnet;
        let mut revision = SccpRouteRevisionV1::staged(
            1,
            SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
                address: [1; 20],
                runtime_code_hash: [2; 32],
            }),
            SccpCommitteePinV1 {
                generation: 1,
                committee_root: [3; 32],
                start_height: 1,
                until_ms: 100,
            },
            100,
            1,
        );
        let mut observed = Observation {
            network: [4; 32],
            instance: [5; 32],
            committee: CommitteeStateV1 {
                generation: 3,
                root: [6; 32],
                start: 20,
                high: 21,
                until_ms: 100,
                equivocated: false,
            },
            checkpoints: BTreeMap::new(),
            now_ms: 100,
            pause: PauseViewV1 {
                parliament_paused: false,
                fast_pause_until_ms: 0,
                control_nonce: 0,
                effective: false,
            },
        };
        assert!(recommendation(network, &revision, None, false).is_none());
        assert!(recommendation(network, &revision, Some(2), true).is_none());
        assert!(matches!(
            recommendation(network, &revision, Some(2), false),
            Some(SccpGovernanceActionV1::QuarantineSccpRevision(_))
        ));
        let pin = SccpCommitteePinV1 {
            generation: 3,
            committee_root: [6; 32],
            start_height: 20,
            until_ms: 100,
        };
        let rotation = |pin| {
            Some(origin::VerifiedProgress {
                rotation: Some(pin),
                frozen_void: false,
            })
        };
        let live = |observed: &Observation, maximum, pin| {
            progress_matches(&revision, Some(maximum), observed, rotation(pin))
        };
        assert!(!live(&observed, 2, pin));
        observed.checkpoints.insert(19, [8; 32]);
        assert!(!progress_matches(&revision, Some(2), &observed, None));
        assert!(live(&observed, 2, pin));
        assert!(recommendation(network, &revision, Some(2), true).is_none());
        assert!(!live(&observed, 3, pin));
        for field in 0..4 {
            let mut changed = pin;
            match field {
                0 => changed.generation += 1,
                1 => changed.start_height += 1,
                2 => changed.committee_root[0] ^= 1,
                _ => changed.until_ms += 1,
            }
            assert!(!live(&observed, 2, changed));
        }
        observed.now_ms = 101;
        assert!(!live(&observed, 2, pin));
        let frozen = Some(origin::VerifiedProgress {
            rotation: None,
            frozen_void: true,
        });
        assert!(!progress_matches(&revision, Some(3), &observed, frozen));
        observed.checkpoints.clear();
        assert!(!progress_matches(&revision, Some(3), &observed, frozen));
        revision.destination_frozen = true;
        assert!(!progress_matches(&revision, Some(3), &observed, frozen));
        observed.checkpoints.insert(19, [8; 32]);
        for missing in [
            None,
            Some(origin::VerifiedProgress::default()),
            rotation(pin),
        ] {
            assert!(!progress_matches(&revision, Some(3), &observed, missing));
        }
        assert!(progress_matches(&revision, Some(3), &observed, frozen));
        assert!(recommendation(network, &revision, Some(3), true).is_none());
        observed.now_ms = 100;
        assert!(!progress_matches(&revision, Some(3), &observed, frozen));
        observed.committee.equivocated = true;
        assert!(progress_matches(&revision, Some(3), &observed, frozen));
        assert!(recommendation(network, &revision, Some(3), true).is_none());
        revision.initial_committee.start_height = observed.committee.start;
        assert!(!observes_installation(&revision, &observed));
        revision.initial_committee.start_height = 1;
        observed.committee.generation = 1;
        observed.committee.start = 1;
        observed.checkpoints.clear();
        assert!(!observes_installation(&revision, &observed));
        observed.committee.root = [3; 32];
        assert!(observes_installation(&revision, &observed));
    }

    #[test]
    fn warn_before_wallet_sends_close_even_while_the_destination_is_live() {
        let params = iroha::data_model::sccp::params::SccpParametersV1::taira_default();
        let until = params.committee_validity_ms;
        let last = params.default_send_until_ms(until).unwrap();
        assert_eq!(send_warning(Some(last), last - WARNING_MS - 1), None);
        let warning = send_warning(Some(last), last - WARNING_MS).unwrap();
        assert_eq!(send_warning(Some(last), last), Some(warning));
        assert_ne!(send_warning(Some(last), last + 1), Some(warning));
        assert_eq!(send_warning(Some(last), last + 1), send_warning(None, 0));
        assert!(!expiry_warning(until, last + 1));
    }

    #[test]
    fn candidates_survive_both_completed_pages_and_retries_at_the_exact_position() {
        let start = TonCursor {
            lt: u64::MAX,
            hash: [0xab; 32],
        };
        for (failed_certificate, failed_successor) in [(true, false), (false, true), (false, false)]
        {
            let mut report = Report::new(SccpNetworkV1::TonMainnet, 1, 100, None, Some(start));
            let mut discovery = Discovery {
                certificates: [1, 2, 3]
                    .map(|tag| SubmitSccpForgeryEvidenceV1 {
                        qc: [tag; 116],
                        header: [0; 221],
                        aggregate_signature: [0; 96],
                        anchor: None,
                    })
                    .into(),
                ton_history_complete: true,
                ..Discovery::default()
            };
            // Stand in for evidence inspection. A refusal in the middle of the
            // page must not suppress the following candidate.
            let verified = report.inspect_certificates(&mut discovery, |evidence| {
                let tag = evidence.qc[0];
                if tag == 2 {
                    ensure!(!failed_certificate, "unavailable signing generation");
                    return Ok(None);
                }
                Ok(Some(evidence::Candidate {
                    network_id: [4; 32],
                    consensus_instance: [5; 32],
                    observed_at_height: 100,
                    evidence_id: [tag; 32],
                    rule: iroha::data_model::sccp::native::SccpForgeryRuleV1::E2,
                    evidence,
                }))
            });
            assert_eq!(verified, !failed_certificate);
            if failed_successor {
                report.finish_page(Err(eyre!("unavailable installed successor")));
            } else {
                report.finish_page(Ok(verified.then_some(discovery)));
            }
            let complete = !failed_certificate && !failed_successor;
            assert_eq!(report.warnings.len(), usize::from(!complete));
            assert_eq!(report.candidates.len(), 2);
            assert_eq!(report.candidates[0].evidence_id, [1; 32]);
            assert_eq!(report.candidates[1].evidence_id, [3; 32]);
            assert_eq!(report.ton_history_end_reached, complete);
            let json = norito::json::to_value(&report).unwrap();
            assert_eq!(json["page_inspection_complete"].as_bool(), Some(complete));
            if complete {
                assert!(report.next_ton.is_none());
                continue;
            }
            let argument = json["next_ton"].as_str().unwrap();
            assert_eq!(
                argument,
                format!("18446744073709551615:{}", "ab".repeat(32))
            );
            assert_eq!(ton_cursor(argument).unwrap(), start);
        }
    }

    #[test]
    fn receipt_cursor_roundtrips_and_preserves_failed_pages() {
        let network = SccpNetworkV1::EthereumMainnet;
        let base = format!("receipt:42:1:3:3:21000:{}", "12".repeat(32));
        let partial = format!(
            "receipt:42:1:3:8:21000:{}:{}",
            "12".repeat(32),
            "34".repeat(32)
        );
        for text in [
            base.clone(),
            format!("{base}:recheck:3"),
            format!("{base}:recheck:123"),
            partial.clone(),
            format!("{partial}:recheck:8"),
        ] {
            let cursor = evm_cursor(&text).unwrap();
            let mut report = Report::new(network, 1, 100, Some(cursor), None);
            report.finish_page(Err(eyre!("receipt unavailable")));
            assert!(!report.page_inspection_complete);
            assert_eq!(report.next_evm.as_deref(), Some(text.as_str()));
            let mut report = Report::new(network, 1, 100, None, None);
            report.finish_page(Ok(Some(Discovery {
                next_evm: Some(cursor),
                ..Discovery::default()
            })));
            assert!(report.page_inspection_complete);
            assert_eq!(report.next_evm.as_deref(), Some(text.as_str()));
        }
        for bad in ["", "2", "-3", "03", "18446744073709551615", "3:4"] {
            assert!(evm_cursor(&format!("{base}:recheck:{bad}")).is_err());
        }
    }

    #[test]
    fn page_completion_distinguishes_idle_polls_from_retries() {
        let network = SccpNetworkV1::EthereumMainnet;
        let cursor = evm_cursor("20:18446744073709551615").unwrap();
        let complete = |report: &Report| {
            norito::json::to_value(report).unwrap()["page_inspection_complete"]
                .as_bool()
                .unwrap()
        };
        let mut first = Report::new(network, 1, 100, None, None);
        first.finish_page(Err(eyre!("missing receipt")));
        assert!(!complete(&first));
        assert!(first.next_evm.is_none());
        for page in [Ok(None), Err(eyre!("transport unavailable"))] {
            let mut retry = Report::new(network, 1, 100, Some(cursor), None);
            retry.finish_page(page);
            assert!(!complete(&retry));
            assert_eq!(retry.next_evm.unwrap(), cursor.argument());
        }
        let mut idle = Report::new(network, 1, 100, Some(cursor), None);
        idle.finish_page(Ok(Some(Discovery {
            next_evm: Some(cursor),
            ..Discovery::default()
        })));
        assert!(complete(&idle));
        assert_eq!(idle.next_evm.unwrap(), cursor.argument());
    }

    #[test]
    fn verified_page_prints_exact_cursor_arguments_including_the_end_of_range() {
        let start = evm_cursor("12:7").unwrap();
        let mut report = Report::new(SccpNetworkV1::EthereumMainnet, 1, 100, Some(start), None);
        report.finish_page(Err(eyre!("transport unavailable")));
        assert_eq!(report.next_evm.as_deref(), Some("12:7"));
        let end = EvmResume::range_end(20);
        report.finish_page(Ok(Some(Discovery {
            next_evm: Some(end),
            ..Discovery::default()
        })));
        let json = norito::json::to_value(&report).unwrap();
        let argument = json["next_evm"].as_str().unwrap();
        assert_eq!(argument, "20:18446744073709551615");
        assert_eq!(evm_cursor(argument).unwrap(), end);

        let cursor = TonCursor {
            lt: u64::MAX - 1,
            hash: [0xf0; 32],
        };
        let mut report = Report::new(SccpNetworkV1::TonTestnet, 1, 100, None, None);
        report.finish_page(Ok(Some(Discovery {
            next_ton: Some(cursor),
            ..Discovery::default()
        })));
        assert_eq!(
            ton_cursor(report.next_ton.as_deref().unwrap()).unwrap(),
            cursor
        );
        report.finish_page(Ok(Some(Discovery {
            ton_history_complete: true,
            ..Discovery::default()
        })));
        assert!(report.next_ton.is_none());
        assert!(report.ton_history_end_reached);
    }

    #[test]
    fn cursors_are_exact_and_expiry_warning_includes_boundary() {
        assert_eq!(
            evm_cursor("12:7").unwrap(),
            EvmResume::Log(EvmCursor {
                block: 12,
                log_index: 7
            })
        );
        for malformed in ["", "12", "-1:0", "1:2:3", "1:+2", "1:18446744073709551616"] {
            assert!(evm_cursor(malformed).is_err());
        }
        assert!(ton_cursor(&format!("1:{}", "ab".repeat(32))).is_ok());
        assert!(ton_cursor(&format!("0:{}", "ab".repeat(32))).is_err());
        assert!(ton_cursor(&format!("1:{}", "00".repeat(32))).is_err());
        assert!(expiry_warning(WARNING_MS + 10, 10));
        assert!(!expiry_warning(WARNING_MS + 10, 9));
        assert!(expiry_warning(0, 0));
    }
}
