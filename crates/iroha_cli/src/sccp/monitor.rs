//! Read-only destination comparison against independently selected original native state.
//!
//! RPC observations are discovery data. Only a verified original-generation signature and
//! an E1–E4 mismatch become an evidence candidate; suggested Parliament actions are unsigned.

use super::{blocking, evidence, origin};
use crate::{Run, RunContext};
use eyre::{Result, ensure, eyre};
use iroha::data_model::{
    bridge::SccpNetworkV1,
    isi::sccp::SubmitSccpForgeryEvidenceV1,
    sccp::{
        deployment::{SccpCommitteePinV1, SccpDeploymentV1},
        governance::{
            SccpAttestDeploymentProgressActionV1, SccpDeploymentProgressV1, SccpGovernanceActionV1,
            SccpRouteRevisionActionV1,
        },
        registry::SccpRouteRevisionV1,
    },
};
use iroha_sccp::v1::{
    committee::CommitteeStateV1,
    evm_abi::PauseViewV1,
    finality::{SccpFinalityHeaderV1, checkpoint_id},
    proof::DestinationV1,
};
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
    /// Exclusive EVM discovery cursor `BLOCK:LOG_INDEX`; requires one exact revision.
    #[arg(long, requires = "revision", conflicts_with = "ton_cursor")]
    evm_cursor: Option<String>,
    /// Next older TON transaction cursor LT:HASH; requires one exact revision.
    #[arg(long, requires = "revision", conflicts_with = "evm_cursor")]
    ton_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, norito::json::JsonSerialize)]
pub struct EvmCursor {
    pub block: u64,
    pub log_index: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, norito::json::JsonSerialize)]
pub struct TonCursor {
    pub lt: u64,
    pub hash: [u8; 32],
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
    pub next_evm: Option<EvmCursor>,
    pub next_ton: Option<TonCursor>,
    pub ton_history_complete: bool,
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
    next_evm: Option<EvmCursor>,
    next_ton: Option<TonCursor>,
    ton_history_complete: bool,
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

fn evm_cursor(text: &str) -> Result<EvmCursor> {
    let (block, index) = text
        .split_once(':')
        .ok_or_else(|| eyre!("EVM cursor is BLOCK:LOG_INDEX"))?;
    Ok(EvmCursor {
        block: decimal(block)?,
        log_index: decimal(index)?,
    })
}
fn ton_cursor(text: &str) -> Result<TonCursor> {
    let (lt, hash) = text
        .split_once(':')
        .ok_or_else(|| eyre!("TON cursor is LT:HASH"))?;
    let lt = decimal(lt)?;
    ensure!(lt != 0, "TON transaction logical time must be positive");
    Ok(TonCursor {
        lt,
        hash: super::parse_word(hash)?,
    })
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

fn recommendation(
    network: SccpNetworkV1,
    revision: &SccpRouteRevisionV1,
    maximum: Option<u64>,
    observed: &Observation,
    matches_original: bool,
    progress: Option<origin::VerifiedProgress>,
) -> Option<SccpGovernanceActionV1> {
    if !revision.forgery_held(maximum) || revision.quarantine.is_some() {
        return None;
    }
    if !matches_original {
        return Some(SccpGovernanceActionV1::QuarantineSccpRevision(
            SccpRouteRevisionActionV1 {
                network,
                revision: revision.revision,
            },
        ));
    }
    if !observes_installation(revision, observed) {
        return None;
    }
    // Discovery cannot establish a rotation or freeze. Both need an original
    // authenticated record. A live pin must also clear the retained forgery.
    let progress = progress?;
    let current = observed.committee;
    let at = match (
        revision.destination_frozen,
        current.is_live(observed.now_ms),
    ) {
        (true, false) if progress.frozen_void => SccpDeploymentProgressV1::Frozen,
        (false, true) => {
            let pin = progress.rotation?;
            let observed_pin = SccpCommitteePinV1 {
                generation: current.generation,
                committee_root: current.root,
                start_height: current.start,
                until_ms: current.until_ms,
            };
            if !pin.is_well_formed()
                || pin.generation <= maximum?
                || pin.generation <= revision.initial_committee.generation
                || pin != observed_pin
            {
                return None;
            }
            SccpDeploymentProgressV1::Generation {
                generation: pin.generation,
                committee_root: pin.committee_root,
            }
        }
        _ => return None,
    };
    Some(SccpGovernanceActionV1::AttestSccpDeploymentProgress(
        SccpAttestDeploymentProgressActionV1 {
            network,
            revision: revision.revision,
            at,
        },
    ))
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
        ensure!(
            after_evm.is_none() || !selected_network.is_some_and(SccpNetworkV1::is_ton),
            "EVM cursor cannot select TON"
        );
        ensure!(
            after_ton.is_none() || selected_network.is_some_and(SccpNetworkV1::is_ton),
            "TON cursor requires an explicit TON network"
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
            let mut report = Report {
                network,
                revision: number,
                original_height: original.height(),
                observation: None,
                warnings: Vec::new(),
                candidates: Vec::new(),
                suggested_action: None,
                next_evm: None,
                next_ton: None,
                ton_history_complete: false,
            };
            let result = (|| -> Result<()> {
                let (observed, discovery) = match pinned {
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
                            reader.monitor_certificates(after_evm)?,
                        )
                    }
                    SccpDeploymentV1::Ton(deployment) => {
                        let reader = super::ton::TonDestination::monitor_connect(
                            &config,
                            deployment.master_account,
                            destination,
                        )?;
                        (
                            reader.monitor_observe()?,
                            reader.monitor_certificates(after_ton)?,
                        )
                    }
                };
                ensure!(
                    observed.network == original.network && observed.instance == original.instance,
                    "destination identity differs from the selected original native root"
                );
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
                for (&height, &header) in &observed.checkpoints {
                    let installing = (observed.committee.generation
                        > revision.initial_committee.generation
                        && height.checked_add(1) == Some(observed.committee.start))
                    .then_some(&observed.committee);
                    // Reopen the signed native decision in our authenticated prefix. The
                    // outgoing generation may have been pruned since installing a live pin.
                    let matches = if height <= original.height() {
                        let proof = client.client().get_sumeragi_finality_proof(
                            NonZeroU64::new(height).ok_or_else(|| eyre!("zero checkpoint"))?,
                            iroha::data_model::block::consensus::SumeragiRootScope::Global,
                        )?;
                        let block = original.verify_retained_block(&proof)?;
                        let x = block.certified_result().header();
                        ensure!(
                            block.height() == height
                                && x.height() == height
                                && x.network_id() == original.network,
                            "checkpoint response coordinates differ"
                        );
                        checkpoint_matches(x, header, installing)
                    } else {
                        false
                    };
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
                let mut discovery_complete = true;
                for certificate in discovery.certificates {
                    match evidence::inspect(context, &client, &self.origin, certificate) {
                        Ok(Some(candidate)) => {
                            matches_original = false;
                            report.candidates.push(candidate);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            discovery_complete = false;
                            report.warnings.push(format!(
                                "Published certificate refused before evidence authority; retain discovery cursor for retry: {error}"
                            ));
                        }
                    }
                }
                let held = revision.forgery_held(maximum)
                    && revision.quarantine.is_none()
                    && matches_original;
                let live = observed.committee.is_live(observed.now_ms);
                let mut progress = None;
                if held && discovery_complete && live != revision.destination_frozen {
                    match super::reconcile::hold_row(&client, network, number)
                        .and_then(|row| original.verified_progress(
                            network, number, row.risk,
                            &client.sccp().light_client(network)?.light_client,
                            &client.sccp().governance_revisions()?,
                        ))
                    {
                        Ok(proofs) => progress = Some(proofs),
                        Err(error) => report.warnings.push(format!(
                            "Cannot authenticate deployment progress at this cut. Hold remains in effect. {error}"
                        )),
                    }
                }
                if discovery_complete || !matches_original {
                    report.suggested_action = recommendation(
                        network,
                        revision,
                        maximum,
                        &observed,
                        matches_original,
                        progress,
                    );
                }
                if held {
                    let warning = if !discovery_complete {
                        "Finish verifying the published certificates before seeking release."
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
                    } else if live && report.suggested_action.is_none() {
                        "The proven rotation does not match the observed installation and checkpoint. Investigate before seeking release."
                    } else if live {
                        "Parliament must review all certificates, handoffs, mints and pending obligations since the last clean review. The proven rotation establishes installation only."
                    } else if !progress.is_some_and(|p| p.frozen_void) {
                        "Re-prove a voidFrozen event from this deployment under the current light client before requesting a release."
                    } else if !observes_installation(revision, &observed) {
                        "Missing the original pin or installing handoff. Check the historical rotation certificate and checkpoint events before seeking release."
                    } else {
                        "Review all certificates, installing handoffs and pending mints since the last clean review before attesting. A proven freeze alone cannot establish a clean history."
                    };
                    report.warnings.push(warning.into());
                }
                report.next_evm = if discovery_complete {
                    discovery.next_evm
                } else {
                    after_evm
                };
                report.next_ton = if discovery_complete {
                    discovery.next_ton
                } else {
                    after_ton
                };
                report.ton_history_complete = discovery_complete && discovery.ton_history_complete;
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
                Ok(())
            })();
            if let Err(error) = result {
                report
                    .warnings
                    .push(format!("Observation unavailable: {error}"));
            }
            reports.push(report);
        }
        context.print_data(&reports)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn held_revision_suggestions_never_attest_divergence_or_unobserved_progress() {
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
        assert!(recommendation(network, &revision, None, &observed, true, None).is_none());
        assert!(recommendation(network, &revision, Some(2), &observed, true, None).is_none());
        assert!(matches!(
            recommendation(network, &revision, Some(2), &observed, false, None),
            Some(SccpGovernanceActionV1::QuarantineSccpRevision(_))
        ));
        assert!(recommendation(network, &revision, Some(3), &observed, true, None).is_none());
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
            recommendation(
                network,
                &revision,
                Some(maximum),
                observed,
                true,
                rotation(pin),
            )
        };
        assert!(live(&observed, 2, pin).is_none());
        observed.checkpoints.insert(19, [8; 32]);
        assert!(recommendation(network, &revision, Some(2), &observed, true, None).is_none());
        assert!(matches!(
            live(&observed, 2, pin),
            Some(SccpGovernanceActionV1::AttestSccpDeploymentProgress(
                SccpAttestDeploymentProgressActionV1 {
                    at: SccpDeploymentProgressV1::Generation { generation: 3, committee_root },
                    ..
                }
            )) if committee_root == pin.committee_root
        ));
        assert!(live(&observed, 3, pin).is_none());
        for field in 0..4 {
            let mut changed = pin;
            match field {
                0 => changed.generation += 1,
                1 => changed.start_height += 1,
                2 => changed.committee_root[0] ^= 1,
                _ => changed.until_ms += 1,
            }
            assert!(live(&observed, 2, changed).is_none());
        }
        assert!(matches!(
            recommendation(network, &revision, Some(2), &observed, false, rotation(pin)),
            Some(SccpGovernanceActionV1::QuarantineSccpRevision(_))
        ));
        observed.now_ms = 101;
        assert!(live(&observed, 2, pin).is_none());
        let frozen = Some(origin::VerifiedProgress {
            rotation: None,
            frozen_void: true,
        });
        assert!(recommendation(network, &revision, Some(3), &observed, true, frozen).is_none());
        observed.checkpoints.clear();
        assert!(recommendation(network, &revision, Some(3), &observed, true, frozen).is_none());
        revision.destination_frozen = true;
        assert!(recommendation(network, &revision, Some(3), &observed, true, frozen).is_none());
        observed.checkpoints.insert(19, [8; 32]);
        for missing in [
            None,
            Some(origin::VerifiedProgress::default()),
            rotation(pin),
        ] {
            assert!(
                recommendation(network, &revision, Some(3), &observed, true, missing).is_none()
            );
        }
        assert!(matches!(
            recommendation(network, &revision, Some(3), &observed, true, frozen),
            Some(SccpGovernanceActionV1::AttestSccpDeploymentProgress(
                SccpAttestDeploymentProgressActionV1 {
                    at: SccpDeploymentProgressV1::Frozen,
                    ..
                }
            ))
        ));
        observed.now_ms = 100;
        assert!(recommendation(network, &revision, Some(3), &observed, true, frozen).is_none());
        observed.committee.equivocated = true;
        assert!(matches!(
            recommendation(network, &revision, Some(3), &observed, true, frozen),
            Some(SccpGovernanceActionV1::AttestSccpDeploymentProgress(
                SccpAttestDeploymentProgressActionV1 {
                    at: SccpDeploymentProgressV1::Frozen,
                    ..
                }
            ))
        ));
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
    fn cursors_are_exact_and_expiry_warning_includes_boundary() {
        assert_eq!(
            evm_cursor("12:7").unwrap(),
            EvmCursor {
                block: 12,
                log_index: 7
            }
        );
        for malformed in ["", "12", "-1:0", "1:2:3", "1:+2", "1:18446744073709551616"] {
            assert!(evm_cursor(malformed).is_err());
        }
        assert!(ton_cursor(&format!("1:{}", "ab".repeat(32))).is_ok());
        assert!(ton_cursor(&format!("0:{}", "ab".repeat(32))).is_err());
        assert!(expiry_warning(WARNING_MS + 10, 10));
        assert!(!expiry_warning(WARNING_MS + 10, 9));
        assert!(expiry_warning(0, 0));
    }
}
