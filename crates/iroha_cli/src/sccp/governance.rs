//! `iroha sccp governance`: SCCP proposals to the SORA Parliament (`specs/sccp.md` §4.14.3).
//!
//! The Parliament governs production SCCP routes. `propose` builds an
//! `SccpGovernanceProposalV1` whose `base_revisions` are Taira's current per-subject revisions,
//! runs the static checks and submits `ProposeSccpRouteGovernance`; attempts and lifecycle
//! transitions are permissionless (`iroha gov parliament`).
//!
//! `drive` is the Parliament driver of §4.14.5 item 4. It has no discretion: it creates the
//! first attempt of every eligible open proposal, oldest first, and submits only the
//! permissionless initial or retry sortition request derived from a checked anonymous attempt. Shared block-start work and
//! keepalives advance the clock. The driver has no ballot, exact-height or tick authority.
//! Registration bundles wait for reconciliation readiness. Several drivers are harmless: a duplicate transition fails and pays its fee.
//!
//! `show` returns the proposal body, current-revision verdict, deployment checks and attempts.
//!
//! On a test network whose genesis fixed `sccp_test_network_operator` (§4.14.8), the same `propose`
//! signed by that operator is enacted at once instead of being put before the Parliament.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, eyre};
use iroha::{
    client::Client,
    data_model::{
        NetworkId,
        governance::{
            anonymous_ballot::{
                AnonymousParliamentTransitionV1 as Intent, CreateAnonymousParliamentAttemptV1,
                SubmitAnonymousParliamentTransitionV1,
            },
            types::{
                GovernanceAttemptId, GovernanceAttemptStatusV1, ProposalKind,
                SccpRouteGovernanceProposal,
            },
        },
        isi::{InstructionBox, governance::ProposeSccpRouteGovernance},
        sccp::governance::{
            SccpGovernanceActionV1, SccpGovernanceBaseRevisionV1, SccpGovernanceProposalV1,
        },
    },
};
use iroha_sccp::api::SccpGovernanceProposalStatusV1;

use crate::{Run, RunContext};

/// `iroha sccp governance` subcommands.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Propose SCCP actions to the Parliament against Taira's current revisions.
    Propose(ProposeArgs),
    /// Show a proposal body, current-revision verdict, deployment checks and attempts.
    Show(ShowArgs),
    /// Show governance readiness from the current committed state.
    Readiness,
    /// Show Taira's nonzero per-subject governance revisions.
    Revisions,
    /// Run the Parliament driver: carry SCCP proposals through their Parliament attempts.
    Drive(DriveArgs),
}

/// Arguments of `iroha sccp governance show`.
#[derive(clap::Args, Debug)]
pub struct ShowArgs {
    /// Proposal content id (32-byte hexadecimal).
    pub content_id: String,
}

/// Arguments of `iroha sccp governance drive`.
#[derive(clap::Args, Debug)]
pub struct DriveArgs {
    /// Milliseconds between polls.
    #[arg(long, default_value_t = 500)]
    pub poll_interval_ms: u64,
    /// Retry still-needed intents after this interval even if the tip has not advanced.
    #[arg(long, default_value_t = 4_000)]
    pub retry_interval_ms: u64,
    /// Stop after this many polls; 0 runs until interrupted.
    #[arg(long, default_value_t = 0)]
    pub polls: u64,
}

/// One driver submission.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(
    variant_size_differences,
    reason = "the driver holds one step per poll; boxing the sortition intent saves nothing"
)]
enum DriveStep {
    /// Create the first attempt of an admissible proposal.
    CreateAttempt(Box<ProposalKind>),
    /// A permissionless initial draw or retry. Other actions require individual seats.
    Sortition(Box<SubmitAnonymousParliamentTransitionV1>),
}

impl DriveStep {
    fn sortition(governance_attempt_id: GovernanceAttemptId, transition: Intent) -> Self {
        Self::Sortition(Box::new(SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id,
            transition,
        }))
    }

    /// Candidate height used to expire this submission's retry suppression.
    fn candidate_height(observed_tip: u64) -> Option<u64> {
        observed_tip.checked_add(1)
    }

    /// Key remembered until candidate commitment or the bounded retry interval.
    fn key(&self) -> String {
        match self {
            Self::CreateAttempt(kind) => {
                format!("create:{}", hex::encode(kind.fingerprint()))
            }
            Self::Sortition(request) => {
                format!("sortition:{}", request.governance_attempt_id.to_hex())
            }
        }
    }
}

/// Admissible open proposals without an attempt, in canonical creation order.
fn proposals_to_attempt(
    proposals: &[SccpGovernanceProposalStatusV1],
    reconciliation_available: bool,
) -> Vec<ProposalKind> {
    let mut proposals: Vec<_> = proposals
        .iter()
        .filter(|proposal| proposal.admissible && proposal.latest_attempt.is_none())
        // Only new registrations need this predicate. Never suppress progress
        // on an existing attempt or unrelated governance work.
        .filter(|p| {
            reconciliation_available
                || !p
                    .proposal
                    .actions
                    .iter()
                    .any(|a| matches!(a, SccpGovernanceActionV1::RegisterRoute(_)))
        })
        .collect();
    proposals.sort_by_key(|proposal| (proposal.created_height, *proposal.content_id.as_bytes()));
    proposals
        .into_iter()
        .map(|proposal| {
            ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
                proposal: Box::new(proposal.proposal.clone()),
            })
        })
        .collect()
}

/// Read the exact anonymous attempt. The retired timed-OVN plan cannot drive SCCP.
fn sortition_step(
    network: NetworkId,
    proposal: &SccpGovernanceProposalStatusV1,
    read: impl FnOnce(
        &GovernanceAttemptId,
    ) -> Result<
        iroha_core::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1,
    >,
) -> Result<Option<DriveStep>> {
    let Some(snapshot) = proposal.latest_attempt else {
        return Ok(None);
    };
    if snapshot.status != GovernanceAttemptStatusV1::Active {
        return Ok(None);
    }
    let state = read(&snapshot.id)?;
    let ProposalKind::SccpRouteGovernance(content) = state.proposal() else {
        return Err(eyre!(
            "the anonymous attempt belongs to another proposal kind"
        ));
    };
    if *state.attempt() != snapshot
        || snapshot.proposal_content_id != proposal.content_id
        || content.proposal.as_ref() != &proposal.proposal
        || proposal.proposal.network_id != network
        || state.purpose().require_production().is_err()
    {
        return Err(eyre!(
            "SCCP requires the original qualified anonymous attempt"
        ));
    }
    Ok(crate::gov::sortition_intent(&state)?
        .map(|intent| DriveStep::sortition(snapshot.id, intent)))
}

fn step_instructions(step: &DriveStep) -> Result<Vec<InstructionBox>> {
    match step {
        DriveStep::CreateAttempt(kind) => Ok(vec![
            CreateAnonymousParliamentAttemptV1 {
                proposal: kind.as_ref().clone(),
                attempt_sequence: 0,
            }
            .into(),
        ]),
        DriveStep::Sortition(request)
            if matches!(
                request.transition,
                Intent::RegisterInitialSortition | Intent::RegisterSortitionRetry
            ) =>
        {
            request.validate_static().map_err(|reason| eyre!(reason))?;
            Ok(vec![request.as_ref().clone().into()])
        }
        DriveStep::Sortition(..) => Err(eyre!(
            "SCCP driver cannot submit a discretionary transition"
        )),
    }
}

/// Retry only after the candidate commits or a bounded local retry interval elapses.
/// A lost submit response cannot suppress a necessary intent forever on an idle chain.
fn retire_submissions(
    sent: &mut BTreeMap<String, (u64, Instant)>,
    tip: u64,
    now: Instant,
    retry: Duration,
) {
    sent.retain(|_, (candidate, submitted)| {
        tip < *candidate && now.saturating_duration_since(*submitted) < retry
    });
}

/// Observations cannot open an unavailable launch gate or silently switch chains.
fn validate_drive_source(
    network: NetworkId,
    observed: [u8; 32],
    binding_available: bool,
    hold_ms: Option<u64>,
    latency_ms: Option<u64>,
) -> Result<()> {
    if &observed != network.as_bytes() {
        return Err(eyre!(
            "the peer's network identity differs from the configured chain"
        ));
    }
    if !binding_available {
        return Err(eyre!(
            "the qualified Parliament ballot is unavailable; SCCP governance remains closed"
        ));
    }
    if !matches!((hold_ms, latency_ms), (Some(hold), Some(ms)) if ms > 0 && ms < u64::MAX && ms <= hold)
    {
        return Err(eyre!(
            "SCCP needs a finite qualified Parliament attempt latency covered by the fast pause hold"
        ));
    }
    Ok(())
}

/// Run the Parliament driver until `args.polls` polls (0: until interrupted).
fn drive<C: RunContext>(context: &mut C, args: &DriveArgs) -> Result<()> {
    let client = super::blocking(context)?;
    let parliament: Client = context.client_from_config()?;
    let poll_interval = Duration::from_millis(args.poll_interval_ms.max(100));
    let retry_interval = Duration::from_millis(args.retry_interval_ms.max(100));
    // Every retry re-reads the committed plan; a prior submit never grants authority.
    let mut sent: BTreeMap<String, (u64, Instant)> = BTreeMap::new();
    let mut polls = 0_u64;
    loop {
        polls = polls.saturating_add(1);
        let capabilities = client.sccp().capabilities()?;
        let readiness = client.sccp().governance_readiness()?;
        validate_drive_source(
            context.config().network_id,
            capabilities.network_id,
            capabilities.parliament_binding_ballot_available
                && readiness.parliament_binding_ballot_available,
            capabilities.parameters.map(|p| p.fast_pause_hold_ms),
            readiness.attempt_latency_ms,
        )?;
        let tip = client.status().get()?.blocks;
        retire_submissions(&mut sent, tip, Instant::now(), retry_interval);
        let proposals = client.sccp().governance_proposals()?;
        let mut steps: Vec<_> = proposals_to_attempt(
            &proposals,
            capabilities.reconciliation_available && readiness.reconciliation_available,
        )
        .into_iter()
        .map(|kind| DriveStep::CreateAttempt(Box::new(kind)))
        .collect();
        for proposal in &proposals {
            if let Some(step) = sortition_step(*parliament.network_id(), proposal, |id| {
                crate::gov::read_attempt(&parliament, id)
            })? {
                steps.push(step);
            }
        }
        for step in steps {
            let key = step.key();
            if sent.contains_key(&key) {
                continue;
            }
            let candidate = DriveStep::candidate_height(tip)
                .ok_or_else(|| eyre!("committed height has no next native candidate"))?;
            sent.insert(key.clone(), (candidate, Instant::now()));
            let instructions = step_instructions(&step)?;
            context.println(format_args!("tip {tip}: {key}"))?;
            if let Err(error) = context.finish_unconfirmed(instructions) {
                // A failed transport response is ambiguous. Retain candidate suppression and
                // re-read the original committed plan before attempting the same intent again.
                context.println(format_args!("{key}: {error:#}"))?;
            }
        }
        if args.polls != 0 && polls >= args.polls {
            return Ok(());
        }
        std::thread::sleep(poll_interval);
    }
}

/// Arguments of `iroha sccp governance propose`.
#[derive(clap::Args, Debug)]
pub struct ProposeArgs {
    /// JSON file with the array of `SccpGovernanceActionV1` to apply in order.
    #[arg(long)]
    pub actions: PathBuf,
    /// Print the proposal instead of submitting it.
    #[arg(long)]
    pub dry_run: bool,
}

/// Build the proposal of `actions` under `network_id` with the current `revisions` (absent
/// subjects are at 0) and run every static check (§4.14.3 step 1).
///
/// # Errors
/// Returns the first failed static check.
pub fn build_proposal(
    network_id: NetworkId,
    revisions: &[SccpGovernanceBaseRevisionV1],
    actions: Vec<SccpGovernanceActionV1>,
) -> Result<SccpGovernanceProposalV1> {
    let mut proposal = SccpGovernanceProposalV1 {
        network_id,
        base_revisions: Vec::new(),
        actions,
    };
    proposal.base_revisions = proposal
        .subjects()
        .into_iter()
        .map(|subject| {
            let revision = revisions
                .iter()
                .find(|current| current.subject == subject)
                .map_or(0, |current| current.revision);
            (subject, revision).into()
        })
        .collect();
    proposal
        .validate_static(&network_id)
        .map_err(|error| eyre!("the proposal fails static validation: {error:?}"))?;
    Ok(proposal)
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client = super::blocking(context)?;
        match self {
            Self::Show(args) => context.print_data(
                &client
                    .sccp()
                    .governance_proposal(&super::parse_word(&args.content_id)?)?,
            ),
            Self::Readiness => context.print_data(&client.sccp().governance_readiness()?),
            Self::Revisions => {
                let revisions = client.sccp().governance_revisions()?;
                context.print_data(&revisions)
            }
            Self::Drive(args) => drive(context, &args),
            Self::Propose(args) => {
                let text = std::fs::read_to_string(&args.actions)
                    .wrap_err_with(|| format!("read {}", args.actions.display()))?;
                let actions: Vec<SccpGovernanceActionV1> = norito::json::from_str(&text)
                    .map_err(|error| eyre!("actions file is not SCCP actions JSON: {error}"))?;
                let revisions = client.sccp().governance_revisions()?;
                let proposal = build_proposal(context.config().network_id, &revisions, actions)?;
                if args.dry_run {
                    return context.print_data(&proposal);
                }
                context.finish(vec![InstructionBox::from(ProposeSccpRouteGovernance {
                    proposal,
                })])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::sccp::{
        governance::{SccpGovernanceSubjectV1, SccpSetParametersActionV1},
        params::SccpParametersV1,
    };

    fn network_id() -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new([3; 32]),
        ))
    }

    fn open_proposal(
        admissible: bool,
        latest_attempt: Option<
            iroha::data_model::governance::anonymous_ballot::AnonymousGovernanceAttemptV1,
        >,
    ) -> SccpGovernanceProposalStatusV1 {
        let proposal = build_proposal(
            network_id(),
            &[],
            vec![SccpGovernanceActionV1::SetParameters(
                SccpSetParametersActionV1 {
                    next: SccpParametersV1::taira_default(),
                },
            )],
        )
        .expect("valid");
        SccpGovernanceProposalStatusV1 {
            content_id: iroha::data_model::governance::types::ProposalContentId::new([4; 32]),
            created_height: 7,
            proposal,
            admissible,
            latest_attempt,
        }
    }

    fn attempt(
        status: GovernanceAttemptStatusV1,
    ) -> iroha::data_model::governance::anonymous_ballot::AnonymousGovernanceAttemptV1 {
        let content = iroha::data_model::governance::types::ProposalContentId::new([4; 32]);
        iroha::data_model::governance::anonymous_ballot::AnonymousGovernanceAttemptV1 {
            id: iroha::data_model::governance::anonymous_ballot::anonymous_governance_attempt_id_v1(
                content, 0,
            ),
            proposal_content_id: content,
            sequence: 0,
            risk_tier: iroha::data_model::governance::types::RiskTierV1::Standard,
            stage: iroha::data_model::governance::types::GovernanceStageV1::Qualification,
            status,
        }
    }

    #[test]
    fn only_admissible_proposals_without_an_attempt_get_one() {
        let fresh = open_proposal(true, None);
        let stale = open_proposal(false, None);
        let running = open_proposal(true, Some(attempt(GovernanceAttemptStatusV1::Active)));
        let kinds = proposals_to_attempt(&[fresh.clone(), stale.clone(), running.clone()], false);
        assert_eq!(kinds.len(), 1);
        assert_eq!(
            kinds[0],
            ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
                proposal: Box::new(fresh.proposal.clone()),
            })
        );
    }

    #[test]
    fn driver_skips_only_new_registrations_without_reconciliation() {
        use iroha::data_model::{
            bridge::SccpNetworkV1,
            sccp::{
                deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
                governance::SccpRegisterRouteActionV1,
            },
        };
        let ordinary = open_proposal(true, None);
        let mut bundled = ordinary.clone();
        bundled
            .proposal
            .actions
            .push(SccpGovernanceActionV1::RegisterRoute(
                SccpRegisterRouteActionV1 {
                    network: SccpNetworkV1::EthereumMainnet,
                    revision: 1,
                    deployment: SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
                        address: [3; 20],
                        runtime_code_hash: [4; 32],
                    }),
                    initial_committee: SccpCommitteePinV1 {
                        generation: 1,
                        committee_root: [5; 32],
                        start_height: 1,
                        until_ms: 7_000,
                    },
                    max_wrapped_supply: 1_000,
                },
            ));
        let proposals = [bundled, ordinary.clone()];
        assert_eq!(
            proposals_to_attempt(&proposals, false),
            proposals_to_attempt(&[ordinary], true)
        );
        assert_eq!(proposals_to_attempt(&proposals, true).len(), 2);
    }

    #[test]
    fn queued_create_attempt_preserves_canonical_fingerprint_and_instruction() {
        let proposal = open_proposal(true, None);
        let kind = proposals_to_attempt(&[proposal], true)
            .pop()
            .expect("one proposal");
        let expected_key = format!("create:{}", hex::encode(kind.fingerprint()));
        let expected: InstructionBox = CreateAnonymousParliamentAttemptV1 {
            proposal: kind.clone(),
            attempt_sequence: 0,
        }
        .into();
        let step = DriveStep::CreateAttempt(Box::new(kind));
        assert_eq!(step.key(), expected_key);
        assert_eq!(step_instructions(&step).unwrap(), vec![expected]);
        assert_eq!(step.key(), expected_key);
    }

    #[test]
    fn driver_never_substitutes_an_unrelated_attempt_or_a_timed_plan() {
        let mut proposal = open_proposal(true, None);
        let absent = || eyre!("no attempt should be read");
        assert_eq!(
            sortition_step(network_id(), &proposal, |_| Err(absent())).unwrap(),
            None
        );
        proposal.latest_attempt = Some(attempt(GovernanceAttemptStatusV1::Certified));
        assert_eq!(
            sortition_step(network_id(), &proposal, |_| Err(absent())).unwrap(),
            None
        );
        let active = attempt(GovernanceAttemptStatusV1::Active);
        proposal.latest_attempt = Some(active);
        let missing = sortition_step(network_id(), &proposal, |id| {
            assert_eq!(*id, active.id);
            Err(eyre!("anonymous attempt unavailable"))
        });
        assert!(
            missing
                .unwrap_err()
                .to_string()
                .contains("anonymous attempt unavailable")
        );
        let bytes = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/governance/anonymous_ballot_http_v1/attempt.nrt"
        ));
        assert!(
            sortition_step(network_id(), &proposal, |_| {
                Ok(norito::decode_from_bytes(bytes).unwrap())
            })
            .is_err()
        );
    }

    #[test]
    fn driver_uses_only_anonymous_sortition_requests_without_clerk_or_ballot_authority() {
        let id = attempt(GovernanceAttemptStatusV1::Active).id;
        for intent in [
            Intent::RegisterInitialSortition,
            Intent::RegisterSortitionRetry,
        ] {
            let step = DriveStep::sortition(id, intent.clone());
            let key = format!("sortition:{}", id.to_hex());
            assert_eq!(step.key(), key);
            let expected: InstructionBox = SubmitAnonymousParliamentTransitionV1 {
                governance_attempt_id: id,
                transition: intent,
            }
            .into();
            assert_eq!(step_instructions(&step).unwrap(), vec![expected]);
            assert_eq!(step.key(), key);
        }
        assert!(
            step_instructions(&DriveStep::sortition(id, Intent::CloseQualificationEarly)).is_err()
        );
    }

    #[test]
    fn retry_suppression_tracks_actual_native_candidate_boundaries() {
        let step = DriveStep::sortition(
            attempt(GovernanceAttemptStatusV1::Active).id,
            Intent::RegisterInitialSortition,
        );
        assert_eq!(DriveStep::candidate_height(40), Some(41));
        assert_eq!(DriveStep::candidate_height(u64::MAX), None);
        let now = Instant::now();
        let retry = Duration::from_secs(4);
        let mut sent =
            BTreeMap::from([(step.key(), (DriveStep::candidate_height(40).unwrap(), now))]);
        retire_submissions(&mut sent, 40, now, retry);
        assert_eq!(sent.len(), 1);
        let mut delayed = sent.clone();
        retire_submissions(&mut sent, 41, now, retry);
        assert!(
            sent.is_empty(),
            "a committed candidate allows re-reading and retrying remaining work"
        );
        retire_submissions(&mut delayed, 40, now + retry, retry);
        assert!(
            delayed.is_empty(),
            "an ambiguous submission must not stall an idle tip forever"
        );
    }

    #[test]
    fn proposal_driver_orders_original_creation_height_before_content_identity() {
        let mut late = open_proposal(true, None);
        late.created_height = 10;
        late.proposal.base_revisions[0].revision = 8;
        let early = open_proposal(true, None);
        let kinds = proposals_to_attempt(&[late, early.clone()], true);
        assert_eq!(kinds.len(), 2);
        let ProposalKind::SccpRouteGovernance(first) = &kinds[0] else {
            panic!("SCCP proposal");
        };
        assert_eq!(*first.proposal, early.proposal);
    }

    #[test]
    fn driver_preserves_closed_binding_gate_and_configured_chain() {
        let network = network_id();
        let observed = *network.as_bytes();
        let check = |binding, hold, latency| {
            validate_drive_source(network, observed, binding, hold, latency)
        };
        assert!(check(true, Some(10), Some(10)).is_ok());
        assert!(check(false, Some(10), Some(1)).is_err());
        assert!(check(true, None, Some(1)).is_err());
        for latency in [None, Some(0), Some(11), Some(u64::MAX)] {
            assert!(check(true, Some(10), latency).is_err());
        }
        assert!(validate_drive_source(network, [0; 32], true, Some(10), Some(1)).is_err());
    }

    #[test]
    fn driver_arguments_reject_retired_ballot_and_tick_modes() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(subcommand)]
            command: Command,
        }
        assert!(Cli::try_parse_from(["governance", "readiness"]).is_ok());
        assert!(Cli::try_parse_from(["governance", "drive", "--polls", "1"]).is_ok());
        for option in ["--release-peer", "--relay-dir", "--tick-interval-ms"] {
            assert!(Cli::try_parse_from(["governance", "drive", option, "1"]).is_err());
        }
    }

    #[test]
    fn proposals_carry_current_revisions_of_their_subjects() {
        let actions = vec![SccpGovernanceActionV1::SetParameters(
            SccpSetParametersActionV1 {
                next: SccpParametersV1::taira_default(),
            },
        )];
        let revisions = vec![
            (SccpGovernanceSubjectV1::Parameters, 4).into(),
            (
                SccpGovernanceSubjectV1::LightClient(
                    iroha::data_model::bridge::SccpNetworkV1::TonMainnet,
                ),
                9,
            )
                .into(),
        ];
        let proposal = build_proposal(network_id(), &revisions, actions.clone()).expect("valid");
        assert_eq!(proposal.base_revisions.len(), 1);
        assert_eq!(proposal.base_revisions[0].revision, 4);
        let fresh = build_proposal(network_id(), &[], actions).expect("valid");
        assert_eq!(fresh.base_revisions[0].revision, 0);
        assert!(build_proposal(network_id(), &[], Vec::new()).is_err());
    }
}
