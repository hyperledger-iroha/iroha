//! Account-signed work of the anonymous Parliament family (design §8.1, §3.2 and §6): create
//! an attempt, register its sortition, answer a public seat, endorse a public finding,
//! register a binding-jury credential and cast that credential's anonymous ballot.
//!
//! Every identifier these commands need is derived from the committed attempt the node serves
//! (`GET /v1/gov/anonymous-ballots/attempts/{id}`): the latest election of a body, the sealed
//! body instance and the ballot scope. Core derives the member and the assignment from the
//! transaction authority, so no command can act for another citizen.
//!
//! The credential secret is written to a new local file (mode 0600 on Unix) before its
//! registration is submitted, and never leaves it; the locked choice is persisted next to it
//! before proving. The ballot envelope is submitted without any client credential, but from
//! this host's network address: network-origin hiding needs a qualified anonymity transport,
//! which the CLI does not provide.

use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, eyre};
use iroha::{
    client::Client,
    data_model::{
        NetworkId,
        account::AccountId,
        governance::{
            anonymous_ballot::{
                AnonymousParliamentTransitionV1, BallotBodyContextV1, BallotChoiceV1,
                BallotScopeV1, BodyDecisionModeV1, CreateAnonymousParliamentAttemptV1,
                ParliamentBallotBoardRecordV1, RegisterParliamentCredentialV1,
                SubmitAnonymousParliamentTransitionV1, anonymous_governance_attempt_id_v1,
            },
            types::{
                AssignmentId, BodyInstanceId, GovernanceAttemptId, ParliamentBody,
                ParliamentSeatAssignmentV1, ProposalContentId, ProposalKind,
            },
        },
        isi::{
            InstructionBox,
            governance::{
                ParliamentEndorsePublicFindingV1, ParliamentInvitationDecisionV1,
                ParliamentRecordInvitationResponseV1,
            },
        },
    },
};
use iroha_core::governance::parliament_anonymous::{
    AnonymousParliamentAttemptStateV1, election::AnonymousElectionV1,
};
use iroha_parliament_ballot::{
    context::ScopedBallotContextV1,
    inputs::scope_v1,
    wallet::{
        BallotDisclosureV1, BallotPreparationOptionsV1, CREDENTIAL_SECRET_BYTES,
        CredentialHandleV1, DisclosureStatementV1, prepare_ballot_v1, prepare_registration_v1,
    },
};

use super::parse_attempt_id;
use crate::{Run, RunContext, busy_retry};

fn parse_body(input: &str) -> Result<ParliamentBody, String> {
    norito::json::from_value(norito::json::Value::from(input)).map_err(|_| {
        format!("unknown Parliament body `{input}` (use a label such as `policy-jury`)")
    })
}

fn parse_hash(input: &str) -> Result<[u8; 32], String> {
    let mut hash = [0_u8; 32];
    if input.len() != 64
        || !input
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || hex::decode_to_slice(input, &mut hash).is_err()
    {
        return Err("must be exactly 64 lowercase hexadecimal characters".to_owned());
    }
    Ok(hash)
}

fn parse_content_id(input: &str) -> Result<ProposalContentId, String> {
    parse_hash(input).map(ProposalContentId::new)
}

fn parse_result_root(input: &str) -> Result<[u8; 32], String> {
    let root = parse_hash(input)?;
    if root.iter().all(|byte| *byte == 0) {
        return Err("must be a non-zero result root".to_owned());
    }
    Ok(root)
}

/// The committed attempt `id`, decoded; a busy node is asked again.
fn read_attempt(
    client: &Client,
    id: &GovernanceAttemptId,
) -> Result<AnonymousParliamentAttemptStateV1> {
    let bytes = busy_retry::retry(busy_retry::Call::Read, "read the attempt", || {
        client.anonymous_parliament_attempt(id)
    })?;
    norito::decode_from_bytes(&bytes)
        .map_err(|error| eyre!("the node served an undecodable anonymous attempt: {error}"))
}

/// The latest election of `body`: the one of the newest generation that drew it.
fn latest_election(
    attempt: &AnonymousParliamentAttemptStateV1,
    body: ParliamentBody,
) -> Result<&AnonymousElectionV1> {
    attempt
        .generations()
        .iter()
        .rev()
        .flat_map(|generation| generation.elections())
        .find(|election| election.body() == body)
        .ok_or_else(|| eyre!("the attempt has registered no election of {body:?} yet"))
}

/// `member`'s rank in `election`: primary or alternate.
fn invitation(election: &AnonymousElectionV1, member: &AccountId) -> Option<&'static str> {
    if election
        .primaries()
        .iter()
        .any(|seat| seat.member == *member)
    {
        Some("primary")
    } else if election
        .alternates()
        .iter()
        .any(|seat| seat.member == *member)
    {
        Some("alternate")
    } else {
        None
    }
}

/// The ballot scope of `body`'s sealed instance in `attempt`.
fn ballot_scope(
    network: &NetworkId,
    id: &GovernanceAttemptId,
    attempt: &AnonymousParliamentAttemptStateV1,
    body: ParliamentBody,
) -> Result<BallotScopeV1> {
    let sealed = attempt
        .sealed_body(body)
        .ok_or_else(|| eyre!("{body:?} is not sealed yet"))?;
    scope_v1(
        network,
        attempt.proposal_digest(),
        id,
        &sealed.body_instance_id,
    )
    .map_err(|error| eyre!("ballot scope: {error:?}"))
}

fn transition(
    governance_attempt_id: GovernanceAttemptId,
    transition: AnonymousParliamentTransitionV1,
) -> Result<InstructionBox> {
    let instruction = SubmitAnonymousParliamentTransitionV1 {
        governance_attempt_id,
        transition,
    };
    instruction
        .validate_static()
        .map_err(|reason| eyre!("invalid anonymous Parliament transition: {reason}"))?;
    Ok(instruction.into())
}

/// Write `bytes` to the new file `path`, readable only by its owner on Unix.
fn write_new_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .wrap_err_with(|| format!("create `{}` (it must not exist)", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .wrap_err_with(|| format!("write `{}`", path.display()))
}

fn read_secret(path: &Path) -> Result<zeroize::Zeroizing<[u8; CREDENTIAL_SECRET_BYTES]>> {
    let text = zeroize::Zeroizing::new(
        std::fs::read_to_string(path)
            .wrap_err_with(|| format!("read credential `{}`", path.display()))?,
    );
    let mut secret = zeroize::Zeroizing::new([0_u8; CREDENTIAL_SECRET_BYTES]);
    hex::decode_to_slice(text.trim_end(), &mut secret[..])
        .map_err(|_| eyre!("`{}` is not a credential file", path.display()))?;
    Ok(secret)
}

/// The file next to `credential` holding its persisted choice lock.
fn choice_path(credential: &Path) -> PathBuf {
    let mut path = credential.as_os_str().to_owned();
    path.push(".choice");
    PathBuf::from(path)
}

/// Print the identifier of one anonymous attempt of a proposal content, offline: participants
/// can start before the attempt exists.
#[derive(clap::Args, Debug)]
pub struct AttemptIdArgs {
    /// Proposal content id: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_content_id)]
    pub content_id: ProposalContentId,
    /// Zero-based retry sequence of the exact proposal content.
    #[arg(long, default_value_t = 0)]
    pub attempt_sequence: u32,
}

impl Run for AttemptIdArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        context.println(
            anonymous_governance_attempt_id_v1(self.content_id, self.attempt_sequence).to_hex(),
        )
    }
}

/// Create the next anonymous attempt of one recorded proposal (permissionless).
#[derive(clap::Args, Debug)]
pub struct CreateAttemptArgs {
    /// JSON file containing one exact tagged `ProposalKind` value.
    #[arg(long, value_name = "PATH")]
    pub proposal: PathBuf,
    /// Zero-based retry sequence of the exact proposal content.
    #[arg(long, default_value_t = 0)]
    pub attempt_sequence: u32,
}

impl Run for CreateAttemptArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let text = std::fs::read_to_string(&self.proposal)
            .wrap_err_with(|| format!("read `{}`", self.proposal.display()))?;
        let proposal: ProposalKind = norito::json::from_str(&text)
            .map_err(|error| eyre!("not a tagged ProposalKind JSON value: {error}"))?;
        let instruction = CreateAnonymousParliamentAttemptV1 {
            proposal,
            attempt_sequence: self.attempt_sequence,
        };
        context.println(format_args!(
            "governance_attempt_id {}",
            instruction.governance_attempt_id().to_hex()
        ))?;
        context.finish(vec![InstructionBox::from(instruction)])
    }
}

/// Show one attempt with what the configured account can do in it.
#[derive(clap::Args, Debug)]
pub struct StatusArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
}

impl Run for StatusArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let me = context.config().account.clone();
        let network = context.config().network_id;
        let id = self.governance_attempt_id;
        let attempt = read_attempt(&client, &id)?;
        let mut bodies = Vec::new();
        for required in &attempt.policy().required_bodies {
            let body = required.body;
            let election = latest_election(&attempt, body).ok();
            let sealed = attempt.sealed_body(body);
            let scope = ballot_scope(&network, &id, &attempt, body)
                .ok()
                .filter(|_| required.decision_mode == BodyDecisionModeV1::AnonymousBallot);
            bodies.push(norito::json!({
                "body": (norito::json::to_value(&body)?),
                "election_attempt_id": (election.map(|election| election.id().to_hex())),
                "election_sequence": (election.map(AnonymousElectionV1::sequence)),
                "my_invitation": (election.and_then(|election| invitation(election, &me))),
                "invitations_closed": (election.map(|election| election.closed().is_some())),
                "body_instance_id": (sealed.map(|sealed| sealed.body_instance_id.to_hex())),
                "sealed_seats": (sealed.map(|sealed| sealed.seats)),
                "ballot_scope": (scope.map(|scope| hex::encode(scope.as_bytes()))),
                "result": (attempt.result(body).map(|_| true)),
            }));
        }
        let summary = norito::json!({
            "governance_attempt_id": (id.to_hex()),
            "account": (me.to_string()),
            "attempt": (norito::json::to_value(attempt.attempt())?),
            "purpose": (norito::json::to_value(attempt.purpose())?),
            "bodies": (bodies),
            "permissionless_due": (norito::json::to_value(&attempt.permissionless_due())?),
            "certified": (attempt.certificate().is_some()),
            "enactment_due_ms": (attempt.enactment_due_ms()),
            "rejection": (attempt.rejection().map(norito::json::to_value).transpose()?),
        });
        context.print_data(&summary)
    }
}

/// Register the initial sortition, or the retry of the bodies left without a roster.
#[derive(clap::Args, Debug)]
pub struct SortitionArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
    /// Register the retry instead of the initial sortition.
    #[arg(long)]
    pub retry: bool,
}

impl Run for SortitionArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let instruction = transition(
            self.governance_attempt_id,
            if self.retry {
                AnonymousParliamentTransitionV1::RegisterSortitionRetry
            } else {
                AnonymousParliamentTransitionV1::RegisterInitialSortition
            },
        )?;
        context.finish(vec![instruction])
    }
}

/// Invitation decision of a public-body seat.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionArg {
    /// Accept the public seat (a binding seat is accepted by `register-credential`).
    Accept,
    /// Decline the seat.
    Decline,
}

/// Answer the configured account's invitation in the latest election of one body.
#[derive(clap::Args, Debug)]
pub struct RespondArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
    /// Body label, for example `rules-committee`.
    #[arg(long, value_parser = parse_body)]
    pub body: ParliamentBody,
    /// Accept or decline the seat.
    #[arg(long, value_enum)]
    pub decision: DecisionArg,
}

impl Run for RespondArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let me = context.config().account.clone();
        let attempt = read_attempt(&client, &self.governance_attempt_id)?;
        let election = latest_election(&attempt, self.body)?;
        if invitation(election, &me).is_none() {
            return Err(eyre!(
                "the configured account holds no invitation in the latest {:?} election",
                self.body
            ));
        }
        let instruction = transition(
            self.governance_attempt_id,
            AnonymousParliamentTransitionV1::RecordInvitationResponse(
                ParliamentRecordInvitationResponseV1 {
                    election_attempt_id: election.id(),
                    body: self.body,
                    decision: match self.decision {
                        DecisionArg::Accept => ParliamentInvitationDecisionV1::Accept,
                        DecisionArg::Decline => ParliamentInvitationDecisionV1::Decline,
                    },
                },
            ),
        )?;
        context.finish(vec![instruction])
    }
}

/// Endorse one public-finding result root of a sealed public body as its member.
#[derive(clap::Args, Debug)]
pub struct EndorseArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
    /// Body label, for example `rules-committee`.
    #[arg(long, value_parser = parse_body)]
    pub body: ParliamentBody,
    /// Root of the complete evidence, deliberation and dissent record (64 lowercase hex).
    #[arg(long, value_parser = parse_result_root)]
    pub result_root: [u8; 32],
}

impl Run for EndorseArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let attempt = read_attempt(&client, &self.governance_attempt_id)?;
        let sealed = attempt
            .sealed_body(self.body)
            .ok_or_else(|| eyre!("{:?} is not sealed yet", self.body))?;
        let instruction = transition(
            self.governance_attempt_id,
            AnonymousParliamentTransitionV1::EndorsePublicFinding(
                ParliamentEndorsePublicFindingV1 {
                    body_instance_id: sealed.body_instance_id,
                    result_root: self.result_root,
                },
            ),
        )?;
        context.finish(vec![instruction])
    }
}

/// Accept a binding-jury seat: write a fresh credential to a new file, then register it.
#[derive(clap::Args, Debug)]
pub struct RegisterCredentialArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
    /// Binding jury label: `policy-jury` or `confirmation-jury`.
    #[arg(long, value_parser = parse_body, default_value = "policy-jury")]
    pub body: ParliamentBody,
    /// New file to write the credential secret to; it must not exist. Keep it until the
    /// ballot is cast: it is the only copy.
    #[arg(long, value_name = "PATH")]
    pub credential: PathBuf,
}

impl Run for RegisterCredentialArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let me = context.config().account.clone();
        let network = context.config().network_id;
        let id = self.governance_attempt_id;
        let attempt = read_attempt(&client, &id)?;
        let election = latest_election(&attempt, self.body)?;
        if invitation(election, &me).is_none() {
            return Err(eyre!(
                "the configured account holds no invitation in the latest {:?} election",
                self.body
            ));
        }
        let handle = CredentialHandleV1::generate_v1(BallotBodyContextV1 {
            network_id: network,
            governance_attempt_id: id,
            election_attempt_id: election.id(),
            body_role: self.body,
        })?;
        let secret = handle.export_secret_v1();
        let encoded = zeroize::Zeroizing::new(hex::encode(&*secret) + "\n");
        write_new_private(&self.credential, encoded.as_bytes())?;
        let registration =
            prepare_registration_v1(&handle, &me, &AssignmentId::derive_v1(election.id(), &me))?;
        // The registration is the sole instruction of its direct signed transaction.
        context.finish(vec![InstructionBox::from(RegisterParliamentCredentialV1 {
            governance_attempt_id: id,
            election_attempt_id: election.id(),
            registration,
        })])
    }
}

/// Ballot choice.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceArg {
    /// Approve.
    Aye,
    /// Reject.
    Nay,
    /// Abstain (counts toward turnout only).
    Abstain,
}

/// Cast the anonymous ballot of a registered credential in its sealed jury.
#[derive(clap::Args, Debug)]
pub struct VoteArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
    /// Binding jury label: `policy-jury` or `confirmation-jury`.
    #[arg(long, value_parser = parse_body, default_value = "policy-jury")]
    pub body: ParliamentBody,
    /// Credential file written by `register-credential`.
    #[arg(long, value_name = "PATH")]
    pub credential: PathBuf,
    /// The choice. Once locked (persisted next to the credential), no other choice is
    /// accepted for this ballot.
    #[arg(long, value_enum)]
    pub choice: ChoiceArg,
    /// Acknowledge the five disclosure statements this command prints.
    #[arg(long)]
    pub acknowledge_disclosure: bool,
    /// Also write the canonical envelope to this new file.
    #[arg(long, value_name = "PATH")]
    pub envelope: Option<PathBuf>,
}

/// The open board of `body`'s sealed jury: `None` before its casting clock runs (one block
/// after the opening) or after it closed.
fn open_board(
    client: &Client,
    network: &NetworkId,
    id: &GovernanceAttemptId,
    attempt: &AnonymousParliamentAttemptStateV1,
    body: ParliamentBody,
) -> Result<Option<(BallotScopeV1, ParliamentBallotBoardRecordV1)>> {
    let scope = ballot_scope(network, id, attempt, body)?;
    let bytes = busy_retry::retry(busy_retry::Call::Read, "read the ballot board", || {
        client.anonymous_ballot_board(&scope)
    })?;
    let board: ParliamentBallotBoardRecordV1 = norito::decode_from_bytes(&bytes)
        .map_err(|error| eyre!("the node served an undecodable board: {error}"))?;
    let open = board.opening.is_some() && board.casting_clock.is_some() && board.closure.is_none();
    Ok(open.then_some((scope, board)))
}

/// Prove, stamp and submit the ballot of the credential in `credential` on `board`, after
/// printing its disclosure and persisting the choice lock next to the credential.
fn cast<C: RunContext>(
    context: &mut C,
    client: &Client,
    board: ParliamentBallotBoardRecordV1,
    credential: &Path,
    choice: ChoiceArg,
    acknowledge_disclosure: bool,
    envelope: Option<&Path>,
) -> Result<()> {
    let ballot = ScopedBallotContextV1::new(board.context, board.body_instance_id)
        .map_err(|error| eyre!("the served ballot context fails its checks: {error:?}"))?;
    let disclosure = BallotDisclosureV1::for_context_v1(&ballot);
    for line in disclosure.render() {
        context.println(format_args!("{line}"))?;
    }
    if !acknowledge_disclosure {
        return Err(eyre!(
            "read the disclosure above and pass --acknowledge-disclosure to cast the ballot"
        ));
    }
    let acknowledgement = disclosure.acknowledge(&DisclosureStatementV1::ALL)?;
    let lock_path = choice_path(credential);
    let persisted = match std::fs::read(&lock_path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).wrap_err_with(|| format!("read `{}`", lock_path.display()));
        }
    };
    let secret = read_secret(credential)?;
    let mut handle =
        CredentialHandleV1::import_v1(*ballot.body_context(), &secret, persisted.as_deref())?;
    let choice = match choice {
        ChoiceArg::Aye => BallotChoiceV1::Aye,
        ChoiceArg::Nay => BallotChoiceV1::Nay,
        ChoiceArg::Abstain => BallotChoiceV1::Abstain,
    };
    let intent = handle.lock_choice_v1(&ballot, choice, &acknowledgement)?;
    if persisted.is_none() {
        write_new_private(&lock_path, &intent.record_bytes()?)?;
    }
    handle.confirm_choice_persisted_v1(&std::fs::read(&lock_path)?)?;
    let submission = prepare_ballot_v1(
        &handle,
        &ballot,
        &acknowledgement,
        BallotPreparationOptionsV1::default(),
        &AtomicBool::new(false),
    )?;
    if let Some(path) = envelope {
        write_new_private(path, submission.as_bytes())?;
    }
    // The node dedupes a ballot by its nullifier, so a busy refusal is sent again.
    busy_retry::retry(busy_retry::Call::Ballot, "submit the ballot", || {
        client.submit_anonymous_ballot(submission.envelope())
    })?;
    context.println(format_args!(
        "submitted the anonymous ballot of scope {}",
        hex::encode(ballot.scope().as_bytes())
    ))
}

impl Run for VoteArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let network = context.config().network_id;
        let id = self.governance_attempt_id;
        let attempt = read_attempt(&client, &id)?;
        let (_, board) = open_board(&client, &network, &id, &attempt, self.body)?
            .ok_or_else(|| eyre!("casting of {:?} is not open", self.body))?;
        cast(
            context,
            &client,
            board,
            &self.credential,
            self.choice,
            self.acknowledge_disclosure,
            self.envelope.as_deref(),
        )
    }
}

/// Take part in one attempt as the configured citizen until it leaves `Active`: accept every
/// public seat and register the Policy Jury credential as soon as the generation is drawn
/// (the invitation window is short, so the registration proof is prepared before the draw),
/// endorse the finding of each sealed public body in which the citizen holds a seat once it
/// reaches Reflection, and cast the jury ballot once casting opens.
///
/// Every submission repeats a busy node's refusal (bounded). A step whose submission failed
/// is sent again while the committed attempt does not show it done and its window is open,
/// at most five times and four seconds apart, so a run never spends fees in an unbounded
/// loop. The single-step commands repeat any of them.
#[derive(clap::Args, Debug)]
pub struct ParticipateArgs {
    /// Governance attempt identifier: 64 lowercase hexadecimal characters.
    #[arg(long, value_parser = parse_attempt_id)]
    pub governance_attempt_id: GovernanceAttemptId,
    /// File of the Policy Jury credential secret: written when the jury election opens, or
    /// read back when an earlier run of `participate` for the same attempt wrote it.
    #[arg(long, value_name = "PATH")]
    pub credential: PathBuf,
    /// The jury choice.
    #[arg(long, value_enum)]
    pub choice: ChoiceArg,
    /// Root of the finding record this member endorses in every public body (64 lowercase
    /// hex). Members who agree on the record endorse the same root.
    #[arg(long, value_parser = parse_result_root)]
    pub result_root: [u8; 32],
    /// Acknowledge the five disclosure statements printed before the ballot.
    #[arg(long)]
    pub acknowledge_disclosure: bool,
    /// Milliseconds between reads of the committed attempt.
    #[arg(long, default_value_t = 500)]
    pub poll_interval_ms: u64,
}

/// The most submissions of one participant step.
const STEP_ATTEMPTS: u32 = 5;
/// The least time between two submissions of one step: enough for the previous one to
/// commit and show in the committed attempt.
const STEP_RETRY_INTERVAL: Duration = Duration::from_secs(4);

/// One step of a participant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    /// Accept the open public seats, in one transaction.
    AcceptSeats,
    /// Register the Policy Jury credential.
    RegisterCredential,
    /// Endorse the finding of one public body.
    Endorse(ParliamentBody),
    /// Cast the jury ballot.
    Cast,
}

/// Submissions per step: how many were sent, and when the last one was.
#[derive(Debug, Default)]
struct StepTries(BTreeMap<Step, (u32, Instant)>);

impl StepTries {
    /// Whether `step`, which the committed attempt still needs, may be sent at `now`.
    fn due(&self, step: Step, now: Instant) -> bool {
        self.0.get(&step).is_none_or(|(sent, last)| {
            *sent < STEP_ATTEMPTS && now.saturating_duration_since(*last) >= STEP_RETRY_INTERVAL
        })
    }

    /// Record a submission of `step` at `now`; returns its number.
    fn record(&mut self, step: Step, now: Instant) -> u32 {
        let entry = self.0.entry(step).or_insert((0, now));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now;
        entry.0
    }
}

/// The assignment `member` holds in `election`, as primary or alternate.
fn assignment_in(election: &AnonymousElectionV1, member: &AccountId) -> Option<AssignmentId> {
    election
        .primaries()
        .iter()
        .chain(election.alternates())
        .find(|seat| seat.member == *member)
        .map(|seat| seat.assignment_id)
}

/// Whether `member` holds one of the sealed `seats`.
fn holds_seat(seats: &[ParliamentSeatAssignmentV1], member: &AccountId) -> bool {
    seats.iter().any(|seat| seat.member == *member)
}

/// The sealed instance of the public `body` whose finding `member` may endorse with `root`
/// at `now_ms`: only a body in which `member` holds a seat, in Reflection before its window
/// closes, undecided, and not yet endorsed or excluded by that seat. The attempt's own rule
/// decides, applied to a copy of the committed attempt.
fn endorsement_due(
    attempt: &AnonymousParliamentAttemptStateV1,
    governance_attempt_id: GovernanceAttemptId,
    body: ParliamentBody,
    member: &AccountId,
    root: [u8; 32],
    now_ms: u64,
) -> Option<BodyInstanceId> {
    let state = attempt.body(body)?;
    if !holds_seat(state.seats(), member) {
        return None;
    }
    let instance = state.sealed_body().body_instance_id;
    attempt
        .clone()
        .endorse_public_finding(governance_attempt_id, instance, root, member, now_ms)
        .ok()?;
    Some(instance)
}

/// The jury credential of `context` and whether it was read back: the secret an earlier run
/// stored at `path`, so a restarted participant registers and casts with the same credential,
/// or a new one stored there before it is used.
fn jury_credential(
    path: &Path,
    context: BallotBodyContextV1,
) -> Result<(CredentialHandleV1, bool)> {
    if path.exists() {
        let secret = read_secret(path)?;
        return Ok((CredentialHandleV1::import_v1(context, &secret, None)?, true));
    }
    let handle = CredentialHandleV1::generate_v1(context)?;
    let secret = handle.export_secret_v1();
    write_new_private(
        path,
        zeroize::Zeroizing::new(hex::encode(&*secret) + "\n").as_bytes(),
    )?;
    Ok((handle, false))
}

/// Milliseconds since the Unix epoch on this host.
fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Submit `instructions` as submission `sent` of one step; report a refusal instead of
/// returning it: the committed attempt decides whether the step is sent again.
fn submit_step<C: RunContext>(
    context: &mut C,
    what: &str,
    sent: u32,
    instructions: Vec<InstructionBox>,
) -> Result<()> {
    match context.finish(instructions) {
        Ok(()) => context.println(format_args!("{what}: committed")),
        Err(error) => context.println(format_args!(
            "{what} (submission {sent} of {STEP_ATTEMPTS}): {error:#}"
        )),
    }
}

impl Run for ParticipateArgs {
    #[allow(clippy::too_many_lines)]
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        const JURY: ParliamentBody = ParliamentBody::PolicyJury;
        let client: Client = context.client_from_config()?;
        let me = context.config().account.clone();
        let network = context.config().network_id;
        let id = self.governance_attempt_id;
        let poll = Duration::from_millis(self.poll_interval_ms.max(100));
        let mut prepared: Option<RegisterParliamentCredentialV1> = None;
        let mut tries = StepTries::default();
        let mut jury_reported = false;
        let mut voted = false;
        let mut last_read_error: Option<String> = None;
        loop {
            // The attempt may not exist yet, and a read may fail transiently: keep polling and
            // report each distinct failure once.
            let attempt = match read_attempt(&client, &id) {
                Ok(attempt) => {
                    last_read_error = None;
                    attempt
                }
                Err(error) => {
                    let message = format!("{error:#}");
                    if last_read_error.as_deref() != Some(message.as_str()) {
                        context.println(format_args!("waiting for the attempt: {message}"))?;
                        last_read_error = Some(message);
                    }
                    std::thread::sleep(poll);
                    continue;
                }
            };
            if attempt.attempt().status
                != iroha::data_model::governance::types::GovernanceAttemptStatusV1::Active
            {
                return context.println(format_args!(
                    "attempt {} is {:?} at stage {:?}",
                    id.to_hex(),
                    attempt.attempt().status,
                    attempt.attempt().stage
                ));
            }
            let now = Instant::now();
            let now_ms = unix_now_ms();
            // The registration proof is ready before the draw opens the invitation window.
            if prepared.is_none()
                && let Ok(election) = latest_election(&attempt, JURY)
                && election.closed().is_none()
            {
                let (handle, resumed) = jury_credential(
                    &self.credential,
                    BallotBodyContextV1 {
                        network_id: network,
                        governance_attempt_id: id,
                        election_attempt_id: election.id(),
                        body_role: JURY,
                    },
                )?;
                let assignment = AssignmentId::derive_v1(election.id(), &me);
                prepared = Some(RegisterParliamentCredentialV1 {
                    governance_attempt_id: id,
                    election_attempt_id: election.id(),
                    registration: prepare_registration_v1(&handle, &me, &assignment)?,
                });
                context.println(format_args!(
                    "credential {} for the Policy Jury",
                    if resumed { "read back" } else { "prepared" }
                ))?;
            }
            // Public seats: accept every invitation still open and unanswered, in one
            // transaction; the attempt's own invitation rule decides.
            let accept = attempt
                .policy()
                .required_bodies
                .iter()
                .filter(|required| required.decision_mode == BodyDecisionModeV1::PublicFinding)
                .filter_map(|required| {
                    let election = latest_election(&attempt, required.body).ok()?;
                    attempt
                        .invitation(id, election.id(), required.body, &me, now_ms)
                        .ok()?;
                    Some(transition(
                        id,
                        AnonymousParliamentTransitionV1::RecordInvitationResponse(
                            ParliamentRecordInvitationResponseV1 {
                                election_attempt_id: election.id(),
                                body: required.body,
                                decision: ParliamentInvitationDecisionV1::Accept,
                            },
                        ),
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            if !accept.is_empty() && tries.due(Step::AcceptSeats, now) {
                let sent = tries.record(Step::AcceptSeats, now);
                let what = format!("accept {} public seats", accept.len());
                submit_step(context, &what, sent, accept)?;
            }
            // Policy Jury: register the prepared credential while its invitation is open.
            if let Ok(election) = latest_election(&attempt, JURY)
                && !election.primaries().is_empty()
            {
                match &prepared {
                    Some(registration) if registration.election_attempt_id == election.id() => {
                        if attempt
                            .invitation(id, election.id(), JURY, &me, now_ms)
                            .is_ok()
                            && tries.due(Step::RegisterCredential, now)
                        {
                            let sent = tries.record(Step::RegisterCredential, now);
                            submit_step(
                                context,
                                "register the Policy Jury credential",
                                sent,
                                vec![registration.clone().into()],
                            )?;
                        }
                    }
                    _ if !jury_reported => {
                        jury_reported = true;
                        if assignment_in(election, &me).is_some() {
                            context.println(format_args!(
                                "invited to the Policy Jury without a credential prepared for \
                                 this election: use `register-credential` and `vote`"
                            ))?;
                        } else {
                            context.println(format_args!("not invited to the Policy Jury"))?;
                        }
                    }
                    _ => {}
                }
            }
            // A jury seat is held once committed State accepted the credential.
            let registered = latest_election(&attempt, JURY).is_ok_and(|election| {
                assignment_in(election, &me)
                    .is_some_and(|assignment| election.accepted().contains(&assignment))
            });
            // Endorse only the findings of bodies in which this citizen holds a seat.
            for required in &attempt.policy().required_bodies {
                let body = required.body;
                if required.decision_mode != BodyDecisionModeV1::PublicFinding
                    || !tries.due(Step::Endorse(body), now)
                {
                    continue;
                }
                let Some(instance) =
                    endorsement_due(&attempt, id, body, &me, self.result_root, now_ms)
                else {
                    continue;
                };
                let sent = tries.record(Step::Endorse(body), now);
                let instruction = transition(
                    id,
                    AnonymousParliamentTransitionV1::EndorsePublicFinding(
                        ParliamentEndorsePublicFindingV1 {
                            body_instance_id: instance,
                            result_root: self.result_root,
                        },
                    ),
                )?;
                submit_step(
                    context,
                    &format!("endorse {body:?}"),
                    sent,
                    vec![instruction],
                )?;
            }
            // The ballot, once casting opens; a failed cast is repeated while it stays open.
            if registered
                && !voted
                && tries.due(Step::Cast, now)
                && let Ok(Some((_, board))) = open_board(&client, &network, &id, &attempt, JURY)
            {
                let sent = tries.record(Step::Cast, now);
                match cast(
                    context,
                    &client,
                    board,
                    &self.credential,
                    self.choice,
                    self.acknowledge_disclosure,
                    None,
                ) {
                    Ok(()) => voted = true,
                    Err(error) => context.println(format_args!(
                        "ballot (submission {sent} of {STEP_ATTEMPTS}): {error:#}"
                    ))?,
                }
            }
            std::thread::sleep(poll);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_roots_parse_exactly() {
        assert_eq!(parse_body("policy-jury"), Ok(ParliamentBody::PolicyJury));
        assert_eq!(
            parse_body("rules-committee"),
            Ok(ParliamentBody::RulesCommittee)
        );
        assert!(parse_body("jury").is_err());
        assert_eq!(parse_result_root(&"0a".repeat(32)), Ok([0x0a; 32]));
        assert!(parse_result_root(&"00".repeat(32)).is_err());
        assert!(parse_result_root(&"0A".repeat(32)).is_err());
        assert_eq!(
            parse_content_id(&"00".repeat(32)),
            Ok(ProposalContentId::new([0; 32])),
            "a content id may be any hash"
        );
        assert!(parse_content_id(&"0".repeat(63)).is_err());
    }

    #[test]
    fn a_step_is_sent_again_only_after_its_interval_and_within_its_bound() {
        let start = Instant::now();
        let mut tries = StepTries::default();
        let step = Step::Endorse(ParliamentBody::RulesCommittee);
        assert!(tries.due(step, start));
        assert_eq!(tries.record(step, start), 1);
        assert!(
            !tries.due(step, start + Duration::from_secs(1)),
            "the previous submission may still commit"
        );
        assert!(
            tries.due(Step::Endorse(ParliamentBody::PolicyJury), start),
            "steps are counted apart"
        );
        let mut at = start;
        for sent in 2..=STEP_ATTEMPTS {
            at += STEP_RETRY_INTERVAL;
            assert!(tries.due(step, at), "submission {sent}");
            assert_eq!(tries.record(step, at), sent);
        }
        assert!(
            !tries.due(step, at + STEP_RETRY_INTERVAL * 10),
            "a step is never sent more than {STEP_ATTEMPTS} times"
        );
    }

    #[test]
    fn only_a_seated_member_endorses_a_body() {
        let account = || AccountId::new(iroha::crypto::KeyPair::random().public_key().clone());
        let (seated, unseated) = (account(), account());
        let seats = vec![ParliamentSeatAssignmentV1 {
            assignment_id: AssignmentId::new([1; 32]),
            member: seated.clone(),
        }];
        assert!(holds_seat(&seats, &seated));
        assert!(!holds_seat(&seats, &unseated));
        assert!(!holds_seat(&[], &seated));
    }

    #[test]
    fn a_credential_file_is_created_once_and_privately() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("credential");
        write_new_private(&path, b"secret").expect("first write");
        assert!(
            write_new_private(&path, b"other").is_err(),
            "an existing credential is never overwritten"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(choice_path(&path), dir.path().join("credential.choice"));
    }

    #[test]
    fn a_credential_file_holds_exactly_one_hex_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("credential");
        let secret = [0x5c_u8; CREDENTIAL_SECRET_BYTES];
        write_new_private(&path, (hex::encode(secret) + "\n").as_bytes()).expect("write");
        assert_eq!(*read_secret(&path).expect("secret"), secret);
        let short = dir.path().join("short");
        write_new_private(&short, b"abcd\n").expect("write");
        assert!(read_secret(&short).is_err());
    }

    #[test]
    fn a_restarted_participant_reads_its_jury_credential_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("credential");
        let context = BallotBodyContextV1 {
            network_id: iroha::data_model::NetworkId::from_genesis_hash(
                iroha::crypto::HashOf::from_untyped_unchecked(iroha::crypto::Hash::new([3; 32])),
            ),
            governance_attempt_id: GovernanceAttemptId::new([4; 32]),
            election_attempt_id: iroha::data_model::governance::types::BodyElectionAttemptId::new(
                [5; 32],
            ),
            body_role: ParliamentBody::PolicyJury,
        };
        let (first, resumed) = jury_credential(&path, context).expect("new credential");
        assert!(!resumed);
        let (again, resumed) = jury_credential(&path, context).expect("stored credential");
        assert!(resumed, "the stored secret is read back, never replaced");
        assert_eq!(*first.export_secret_v1(), *again.export_secret_v1());
    }
}
