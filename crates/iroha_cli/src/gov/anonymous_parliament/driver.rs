//! Drive an attempt from its committed reducer and the public casting board.

mod decision;
pub(crate) use decision::sortition_intent;
mod plan;
mod policy_votes;
pub use plan::Plan;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use decision::{Action, draw_ballot_order, next_actions};
use eyre::{Result, WrapErr, bail, ensure};
use iroha::{blocking::Client as BlockingClient, client::Client, config::Config};
use iroha_core::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1 as Attempt;
use iroha_data_model::{
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1, BallotChoiceV1, ParliamentBallotBoardRecordV1,
        },
        types::{GovernanceAttemptId, ParliamentBody, ProposalKind},
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};

use super::{actions, journal, keepalive, wallet};
use crate::{Run, RunContext};

/// Read and validate the node's complete committed record against the selected network.
pub(crate) fn read_attempt(client: &Client, id: &GovernanceAttemptId) -> Result<Attempt> {
    let bytes = client.anonymous_parliament_attempt(id)?;
    let state: Attempt =
        norito::decode_from_bytes(&bytes).wrap_err("invalid Parliament attempt frame")?;
    ensure!(
        state.attempt().id == *id,
        "Torii returned a different Parliament attempt"
    );
    state
        .validate(client.network_id())
        .wrap_err("invalid committed attempt state")?;
    Ok(state)
}

/// Drive the citizens' signed actions, anonymous ballots and scheduled block production.
#[derive(Debug, clap::Args)]
pub struct Drive {
    /// Directory produced by taira seat-parliament, containing citizen-*.client.toml files.
    #[arg(long)]
    citizens: PathBuf,
    /// Committed RuntimeUpgrade attempt identifier.
    #[arg(long)]
    attempt: GovernanceAttemptId,
    /// Agreed 32-byte finding root shared by the public bodies.
    #[arg(long, value_parser = actions::parse_result_root)]
    finding_root: [u8; 32],
    /// Choice authorized for each seated binding juror.
    #[arg(long, value_enum)]
    vote: Vote,
    /// Private file with one aye, nay, abstain or withhold per sealed Policy seat, in ascending
    /// assignment-ID order. Confirmation seats use --vote. Reuse the identical plan on restart.
    #[arg(long)]
    policy_votes: Option<PathBuf>,
    /// Signed original genesis for a campaign with a different citizen roster. All private configs
    /// must match its complete registered membership and the selected network's genesis identity.
    #[arg(long)]
    citizen_genesis: Option<PathBuf>,
    #[command(flatten)]
    tools: wallet::WalletTools,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum Vote {
    Aye,
    Nay,
    Abstain,
}

impl From<Vote> for BallotChoiceV1 {
    fn from(value: Vote) -> Self {
        match value {
            Vote::Aye => Self::Aye,
            Vote::Nay => Self::Nay,
            Vote::Abstain => Self::Abstain,
        }
    }
}

struct Citizen {
    config_path: PathBuf,
    signing: BlockingClient,
    public: Client,
}

fn read_citizens(
    dir: &Path,
    operator: &Client,
    genesis: Option<&Path>,
) -> Result<BTreeMap<AccountId, Citizen>> {
    let directory = PrivateDirectory::open(dir)?;
    let mut citizens = BTreeMap::new();
    for entry in std::fs::read_dir(directory.path())? {
        let entry = entry?;
        let file = entry.file_name();
        let name = file.to_string_lossy();
        if !name.starts_with("citizen-") || !name.ends_with(".client.toml") {
            continue;
        }
        let config_path = entry.path();
        let bytes = directory
            .read(
                &file,
                iroha_config_base::toml::MAX_TOML_SOURCE_BYTES as usize,
            )
            .wrap_err_with(|| format!("reading private citizen config {name}"))?;
        let (config, _) = Config::load_bytes_with_musubi_publication(&config_path, &bytes)
            .map_err(|_| eyre::eyre!("cannot load citizen config {name}"))?;
        ensure!(
            config.network_id == *operator.network_id() && &config.chain == operator.chain(),
            "citizen config {name} selects a different network"
        );
        let authority = config.account.clone();
        let signing = BlockingClient::new(config.clone())?;
        let mut public_config = config;
        public_config.api_token = None;
        public_config.basic_auth = None;
        let public = Client::builder(public_config).build()?;
        ensure!(
            citizens
                .insert(
                    authority,
                    Citizen {
                        config_path,
                        signing,
                        public
                    }
                )
                .is_none(),
            "duplicate citizen authority in {name}"
        );
    }
    if let Some(path) = genesis {
        let expected = policy_votes::genesis_roster(path, operator.network_id())?;
        ensure!(
            !expected.is_empty() && citizens.keys().eq(expected.iter()),
            "private citizen configs differ from the network's signed genesis roster"
        );
    } else {
        ensure!(
            citizens.len() == 16,
            "expected the 16 distinct genesis citizen configs in {}, found {}",
            dir.display(),
            citizens.len()
        );
    }
    Ok(citizens)
}

fn fix_intent(
    dir: &PrivateDirectory,
    root: &[u8; 32],
    vote: BallotChoiceV1,
    policy_votes: Option<&[Option<BallotChoiceV1>]>,
) -> Result<()> {
    let mut intent = root.to_vec();
    intent.push(vote.proof_code());
    if let Some(votes) = policy_votes {
        // The historical one-choice journal is exactly 33 bytes. An explicit plan always
        // appends at least one choice and is therefore distinct, including an all-Aye plan.
        intent.extend(
            votes
                .iter()
                .map(|value| value.map_or(u8::MAX, BallotChoiceV1::proof_code)),
        );
    }
    if let Some(saved) = dir.read_optional("decision", intent.len())? {
        ensure!(
            saved.as_slice() == intent,
            "finding root or ballot choice differs from this attempt's saved decision"
        );
    } else {
        dir.write_atomic("decision", &intent, PublishMode::CreateNew)?;
        dir.sync()?;
    }
    Ok(())
}

fn ballot_board(
    client: &Client,
    state: &Attempt,
) -> Result<Option<(ParliamentBody, ParliamentBallotBoardRecordV1)>> {
    for body in [ParliamentBody::PolicyJury, ParliamentBody::ConfirmationJury] {
        if state.opening_at_ms(body).is_some()
            && state.result(body).is_none()
            && !state.is_terminal()
        {
            return Ok(Some((body, wallet::board(client, state, body)?)));
        }
    }
    Ok(None)
}

fn closing_time(board: &ParliamentBallotBoardRecordV1) -> Option<u64> {
    board
        .casting_clock?
        .timestamp_ms
        .checked_add(board.context.policy.binding.casting_window_ms)
}

/// A status read can race State publication immediately after a committed action.
/// Retry only that read. Never replay an action or use a cached governance clock.
fn drive_status(
    mut read: impl FnMut() -> iroha::Result<iroha_torii_shared::status::Status>,
) -> iroha::Result<iroha_torii_shared::status::Status> {
    for delay in [50, 100, 200] {
        match read() {
            Err(
                error @ iroha::Error::StatusUnavailable {
                    reason: Some(iroha::StatusFailureReason::StateBusy),
                    retry_after,
                },
            ) => {
                let pause = Duration::from_millis(delay).max(retry_after.unwrap_or_default());
                if pause > Duration::from_secs(1) {
                    return Err(error);
                }
                thread::sleep(pause);
            }
            other => return other,
        }
    }
    read()
}

impl Run for Drive {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        ensure!(
            !context.input_instructions() && !context.output_instructions(),
            "drive signs and submits transactions directly"
        );
        let operator = context.client_from_config()?;
        let payer = BlockingClient::from_client(operator.clone())?;
        let fee = context.transaction_fee_payment()?;
        let metadata = context.transaction_metadata().cloned().unwrap_or_default();
        let citizens = read_citizens(&self.citizens, &operator, self.citizen_genesis.as_deref())?;
        let public = &citizens
            .first_key_value()
            .expect("nonempty citizen map")
            .1
            .public;
        let root = wallet::attempt_directory(&self.citizens, operator.network_id(), self.attempt)?;
        let lock = root.open_lock("driver.lock")?;
        lock.try_lock()
            .wrap_err("another driver holds this attempt's journal")?;
        let vote = self.vote.into();
        let policy_votes = self
            .policy_votes
            .as_deref()
            .map(policy_votes::load)
            .transpose()?;
        let mut last_stage = None;
        let mut last_height = None;
        loop {
            let state = read_attempt(&operator, &self.attempt)?;
            ensure!(
                matches!(state.proposal(), ProposalKind::RuntimeUpgrade(_)),
                "drive requires a RuntimeUpgrade attempt"
            );
            if last_stage.is_none() && !state.is_terminal() {
                fix_intent(&root, &self.finding_root, vote, policy_votes.as_deref())?;
            }
            let status = state.attempt();
            if last_stage != Some((status.stage, status.status)) {
                context.println(format!(
                    "Attempt {}   {:?}   {:?}",
                    self.attempt.to_hex(),
                    status.stage,
                    status.status
                ))?;
                last_stage = Some((status.stage, status.status));
            }
            if state.is_terminal() {
                if let Some(reason) = state.rejection() {
                    context.println(format!("Rejection {reason:?}"))?;
                }
                if let Some(receipt) = state.execution() {
                    context.println(format!(
                        "Execution {:?} at height {}",
                        receipt.outcome, receipt.at.height
                    ))?;
                }
                return crate::gov::shared::print_with_summary(
                    context,
                    Some(format!(
                        "Terminal attempt {}   {:?}",
                        self.attempt.to_hex(),
                        status.status
                    )),
                    &norito::json!({
                        "attempt": (self.attempt.to_hex()),
                        "status": (format!("{:?}", status.status)),
                        "stage": (format!("{:?}", status.stage)),
                        "execution": (state.execution()),
                        "rejection": (state.rejection()),
                    }),
                );
            }

            let node = drive_status(|| payer.status().get())?;
            let board = ballot_board(public, &state)?;
            let now = node.observed_at_ms;
            let mut sent_signed = false;
            let mut sent_ballot = false;
            let mut round = next_actions(&state, board.as_ref(), now, self.finding_root)?;
            draw_ballot_order(&mut round, &mut rand::rng());
            for action in round {
                let account = action
                    .account()
                    .unwrap_or_else(|| citizens.first_key_value().expect("nonempty citizen map").0);
                let citizen = citizens
                    .get(account)
                    .ok_or_else(|| eyre::eyre!("missing config for invited account {account}"))?;
                let retry = matches!(
                    &action,
                    Action::Transition {
                        intent: AnonymousParliamentTransitionV1::RegisterSortitionRetry,
                        ..
                    }
                );
                let instruction = match action {
                    Action::Transition { intent, .. } => actions::transition(self.attempt, intent)?,
                    Action::Credential { election, seat } => {
                        let dir = root.ensure_child(seat.assignment_id.to_hex())?;
                        wallet::credential(
                            citizen.signing.client(),
                            &state,
                            election,
                            seat.assignment_id,
                            dir.path(),
                            &self.tools,
                        )?
                    }
                    Action::Ballot { body, seat } => {
                        let selected = if body == ParliamentBody::PolicyJury
                            && let Some(votes) = policy_votes.as_deref()
                        {
                            let jury = state
                                .body(body)
                                .ok_or_else(|| eyre::eyre!("Policy Jury has not sealed"))?;
                            let Some(choice) = policy_votes::for_seat(votes, jury.seats(), seat)?
                            else {
                                continue;
                            };
                            choice
                        } else {
                            vote
                        };
                        let dir = root.open_child(seat.assignment_id.to_hex())?;
                        sent_ballot |= wallet::cast(
                            &citizen.public,
                            &state,
                            body,
                            seat,
                            dir.path(),
                            selected,
                            &citizen.config_path,
                            &self.tools,
                        )?;
                        continue;
                    }
                };
                let mut journal_dir = journal::account_directory(&root, account)?;
                // Retry alone has identical payloads in different generations.
                if retry {
                    journal_dir =
                        journal_dir.ensure_child(format!("retry-{}", state.generations().len()))?;
                }
                journal::submit(
                    &citizen.signing,
                    &journal_dir,
                    instruction,
                    fee.clone(),
                    metadata.clone(),
                )?;
                sent_signed = true;
                break; // reread the committed reducer before choosing any further signed action
            }
            if sent_signed {
                continue;
            }
            let due = state.lifecycle_items()?;
            let board = board.as_ref().map(|(_, b)| b);
            let clock_needed =
                board.is_some_and(|b| b.opening.is_some() && b.casting_clock.is_none());
            let board_deadline = board.and_then(|b| {
                if b.opening.is_some() {
                    closing_time(b)
                } else {
                    b.opening_at_ms
                }
            });
            let deadline = due
                .iter()
                .map(|item| item.due_ms)
                .chain(state.enactment_due_ms())
                .chain(board_deadline)
                .min();
            let pulse = !state.awaiting_slots().is_empty()
                || clock_needed
                || deadline.is_some_and(|d| d <= now);
            if pulse && last_height == Some(node.blocks) {
                keepalive::pulse(&payer, fee.clone(), metadata.clone())?;
            } else if !pulse && deadline.is_none() && !sent_ballot {
                bail!(
                    "attempt has no pending citizen action, pulse slot, or scheduled lifecycle deadline"
                );
            }
            // Poll outstanding ballots until the public corpus records them. Future
            // timestamp-only events need a block at the deadline, not throughout the window.
            let poll_ms = if pulse || sent_ballot {
                1000
            } else {
                deadline
                    .unwrap_or(now)
                    .saturating_sub(now)
                    .clamp(1000, 15_000)
            };
            last_height = Some(node.blocks);
            thread::sleep(Duration::from_millis(poll_ms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[test]
    fn drive_retries_only_bounded_status_publication_contention() {
        use iroha::{Error::StatusUnavailable, StatusFailureReason as Reason};

        let busy = || StatusUnavailable {
            reason: Some(Reason::StateBusy),
            retry_after: None,
        };
        let mut reads = 0;
        let status = drive_status(|| {
            reads += 1;
            if reads == 1 {
                return Err(busy());
            }
            Ok(iroha_torii_shared::status::Status {
                blocks: 442,
                ..Default::default()
            })
        })
        .unwrap();
        assert_eq!((reads, status.blocks), (2, 442));

        reads = 0;
        assert!(matches!(
            drive_status(|| {
                reads += 1;
                Err(busy())
            }),
            Err(StatusUnavailable {
                reason: Some(Reason::StateBusy),
                ..
            })
        ));
        assert_eq!(reads, 4);

        for (reason, retry_after) in [
            (None, None),
            (Some(Reason::JournalMismatch), None),
            (Some(Reason::DeadlineElapsed), None),
            (Some(Reason::StateBusy), Some(Duration::from_secs(2))),
        ] {
            reads = 0;
            let result = drive_status(|| {
                reads += 1;
                Err(StatusUnavailable {
                    reason,
                    retry_after,
                })
            });
            assert!(matches!(
                result,
                Err(StatusUnavailable { reason: actual, retry_after: hint })
                    if actual == reason && hint == retry_after
            ));
            assert_eq!(reads, 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn driver_rejects_a_nonprivate_citizen_config_before_parsing_it() -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir()?;
        let root = PrivateDirectory::open_or_create(temp.path().join("citizens"))?;
        let name = "citizen-00.client.toml";
        root.write_atomic(name, b"invalid TOML", PublishMode::CreateNew)?;
        std::fs::set_permissions(
            root.path().join(name),
            std::fs::Permissions::from_mode(0o644),
        )?;
        let operator = Client::builder(crate::fallback_config()).build()?;
        let error = read_citizens(root.path(), &operator, None)
            .err()
            .expect("private source required");
        assert!(error.to_string().contains("reading private citizen config"));
        Ok(())
    }

    #[test]
    fn parse_driver_explicit_choices_and_read_only_plan() {
        let id = "ab".repeat(32);
        let args = [
            "iroha",
            "app",
            "gov",
            "anonymous-parliament",
            "drive",
            "--attempt",
            &id,
            "--citizens",
            "keys",
        ];
        assert!(crate::Args::try_parse_from(args).is_err());
        assert!(
            crate::Args::try_parse_from(args.into_iter().chain([
                "--finding-root",
                &id,
                "--vote",
                "aye",
                "--ballot-peer",
                "http://remote.example/",
            ]))
            .is_err()
        );
        assert!(
            crate::Args::try_parse_from(args.into_iter().chain([
                "--finding-root",
                &id,
                "--vote",
                "aye",
                "--ballot-peer",
                "https://peer.example/",
                "--ballot-peer",
                "http://127.0.0.1:8080/",
            ]))
            .is_ok()
        );
        assert!(
            crate::Args::try_parse_from([
                "iroha",
                "app",
                "gov",
                "anonymous-parliament",
                "plan",
                "--attempt",
                &id
            ])
            .is_ok()
        );
    }

    #[test]
    fn restart_preserves_the_authorized_vote_and_finding() {
        let dir = tempfile::tempdir().unwrap();
        let root = PrivateDirectory::open_or_create(dir.path().join("private")).unwrap();
        fix_intent(&root, &[1; 32], BallotChoiceV1::Aye, None).unwrap();
        fix_intent(&root, &[1; 32], BallotChoiceV1::Aye, None).unwrap();
        assert!(fix_intent(&root, &[2; 32], BallotChoiceV1::Aye, None).is_err());
        assert!(fix_intent(&root, &[1; 32], BallotChoiceV1::Nay, None).is_err());
        assert!(fix_intent(&root, &[1; 32], BallotChoiceV1::Aye, Some(&[None])).is_err());
    }
}
