//! Shared native wallet boundary for the SDKs. No operation here opens a network connection.
//!
//! The application obtains an authenticated enrollment or seal independently. It chooses
//! one private directory per seat and shows the entire disclosure before passing back the
//! acknowledged text. Only the public instruction or envelope crosses the language boundary.
//! The job retains the directory handle through publication so a path replacement cannot
//! redirect the write. A cancelled job can leave its enrollment and durable choice in place.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    governance::{
        anonymous_ballot::{
            ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1, BALLOT_BOARD_RECORD_MAX_BYTES_V1,
            BALLOT_CONTEXT_MAX_BYTES_V1, BallotBodyContextV1, BallotChoiceV1,
            ParliamentBallotBoardRecordV1, RegisterParliamentCredentialV1,
            RegistrationProofBytesV1, digests::verify_stamp_encoded_v1,
        },
        types::AssignmentId,
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use zeroize::Zeroizing;

use super::{
    BallotDisclosureAcknowledgementV1, BallotDisclosureV1, BallotPreparationOptionsV1,
    BallotSubmissionV1, CREDENTIAL_SECRET_BYTES, CancellationV1, CredentialHandleV1,
    DisclosureStatementV1, JobOutcomeV1, WalletCancelHandleV1, WalletJobV1,
    prepare::{prepare_registration_with, registration_prover},
    prepare_ballot_v1,
};
use crate::{
    ballot::{CastingWindowStatusV1, verify_ballot_proof_v1},
    board::BallotBoardV1,
    context::ScopedBallotContextV1,
    entropy::OsEntropy,
    registration::verify_registration_v1,
};

const ENROLLMENT: &str = "enrollment.nrt";
const CREDENTIAL: &str = "credential";
const REGISTRATION: &str = "registration.nrt";
const REGISTRATION_MAX: usize = RegistrationProofBytesV1::LENGTH + 4096;
const MAX_INTENT_BYTES: usize = 4096;
/// Durable intent, private even though the eventual vote is public.
pub const INTENT: &str = "ballot-intent.nrt";
/// Confirmed envelope used for exact retransmission.
pub const READY: &str = "ready-ballot.nrt";

/// Host-visible errors contain no operating-system diagnostics, paths, or voter data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LocalWalletErrorV1 {
    /// Invalid public argument, unknown choice or out-of-bounds frame.
    #[error("invalid Parliament wallet input")]
    Input,
    /// Wrong assignment, body, credential, or registration.
    #[error("invalid or conflicting Parliament enrollment")]
    Enrollment,
    /// Current board contradicts the authenticated record or network.
    #[error("invalid or mismatched Parliament board")]
    Board,
    /// A casting deadline or opening condition was not met.
    #[error("Parliament casting window is not open")]
    Window,
    /// The user has not acknowledged this exact disclosure.
    #[error("Parliament disclosure was not acknowledged")]
    Disclosure,
    /// Local storage unavailable, conflicting, or corrupt.
    #[error("Parliament wallet storage unavailable or inconsistent")]
    Storage,
    /// The durable intent or saved envelope is inconsistent with this choice.
    #[error("Parliament ballot does not match the confirmed choice")]
    Choice,
    /// No proof or valid stamped envelope was produced.
    #[error("Parliament wallet preparation failed")]
    Preparation,
    /// A cancellation request won publication.
    #[error("Parliament wallet operation cancelled")]
    Cancelled,
    /// Someone already acquired the single result.
    #[error("Parliament wallet result already taken")]
    Finished,
}

use LocalWalletErrorV1 as Error;
type Result<T> = std::result::Result<T, Error>;

impl From<io::Error> for LocalWalletErrorV1 {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

enum Pending {
    Registration(PrivateDirectory, Box<RegisterParliamentCredentialV1>),
    Ballot(PrivateDirectory, BallotSubmissionV1, Option<u64>),
}

impl Pending {
    // Only the winner of WalletJobV1::finish may publish a proof. If two callers produced
    // different proofs at once, only the exact saved bytes can leave the wallet.
    fn publish(self) -> Result<Vec<u8>> {
        self.publish_with_clock(now_ms)
    }

    fn publish_with_clock(self, mut clock: impl FnMut() -> Result<u64>) -> Result<Vec<u8>> {
        match self {
            Self::Registration(owner, instruction) => {
                save_registration(&owner, &instruction)?;
                norito::json::to_json(&*instruction)
                    .map(String::into_bytes)
                    .map_err(|_| Error::Preparation)
            }
            Self::Ballot(owner, submission, closing) => {
                let mut check_window = || {
                    if let Some(at) = closing
                        && clock()? >= at
                    {
                        return Err(Error::Window);
                    }
                    Ok(())
                };
                check_window()?;
                confirm_submission_v1(&owner, &submission)?;
                let bytes = submission.as_bytes().to_vec();
                // Storage sync and readback can span the deadline. Keep the confirmed
                // envelope and intent intact, but never give a late result to the host.
                check_window()?;
                Ok(bytes)
            }
        }
    }
}

/// One native worker. Dropping it unfinished cancels and joins it. Callers that wrap
/// this in a shared handle must keep it alive during finish and dispose of it afterwards.
pub struct LocalWalletJobV1 {
    cancel: WalletCancelHandleV1,
    job: Mutex<Option<WalletJobV1<Result<Pending>>>>,
}

impl LocalWalletJobV1 {
    fn start(work: impl FnOnce(&AtomicBool) -> Result<Pending> + Send + 'static) -> Result<Self> {
        let job = WalletJobV1::spawn("parliament-local", move |stop| Ok(work(stop)))
            .map_err(|_| Error::Preparation)?;
        Ok(Self {
            cancel: job.cancellation(),
            job: Mutex::new(Some(job)),
        })
    }

    /// Suppress future publication, including while a different thread waits in finish.
    /// Returns false if the publication decision has already been taken.
    pub fn cancel(&self) -> bool {
        !matches!(self.cancel.cancel(), CancellationV1::TooLate)
    }

    /// Join and return either UTF-8 registration instruction JSON or a canonical vote
    /// envelope. This may block. Use a background thread in applications.
    ///
    /// # Errors
    /// Returns the operation error, cancellation, or a repeated finish error.
    /// If a known casting deadline expires during durable confirmation, the
    /// envelope stays on disk and no bytes are returned.
    pub fn finish(&self) -> Result<Vec<u8>> {
        let job = self
            .job
            .lock()
            .map_err(|_| Error::Preparation)?
            .take()
            .ok_or(Error::Finished)?;
        match job.finish() {
            JobOutcomeV1::Published(result) => result?.publish(),
            JobOutcomeV1::Discarded(_) => Err(Error::Cancelled),
            JobOutcomeV1::WorkerPanicked | JobOutcomeV1::Failed(_) => Err(Error::Preparation),
        }
    }
}

fn directory(path: &str) -> Result<PathBuf> {
    if path.len() > 4096 || path.contains('\0') || !Path::new(path).is_absolute() {
        return Err(Error::Input);
    }
    Ok(PathBuf::from(path))
}

fn network_id(value: &str) -> Result<NetworkId> {
    if value.len() > 128 {
        return Err(Error::Input);
    }
    value.parse().map_err(|_| Error::Input)
}

fn create_once(owner: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<()> {
    match owner.write_atomic(name, bytes, PublishMode::CreateNew) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    owner.sync()?;
    Ok(())
}

fn confirm(owner: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<()> {
    if owner.read_optional(name, bytes.len())?.is_none() {
        create_once(owner, name, bytes)?;
    }
    owner.sync()?;
    if owner.read(name, bytes.len())?.as_slice() != bytes {
        return Err(Error::Storage);
    }
    Ok(())
}

fn validate_seat(
    body: &BallotBodyContextV1,
    account: &AccountId,
    assignment: &AssignmentId,
) -> Result<()> {
    body.validate().map_err(|_| Error::Enrollment)?;
    if body.governance_attempt_id.as_bytes() == &[0; 32]
        || body.election_attempt_id.as_bytes() == &[0; 32]
        || assignment.as_bytes() == &[0; 32]
        || AssignmentId::derive_checked_v1(body.election_attempt_id, account)
            .map_err(|_| Error::Enrollment)?
            != *assignment
    {
        return Err(Error::Enrollment);
    }
    Ok(())
}

fn registration(
    owner: &PrivateDirectory,
    body: BallotBodyContextV1,
    account: &AccountId,
    assignment: &AssignmentId,
    stop: &AtomicBool,
) -> Result<RegisterParliamentCredentialV1> {
    validate_seat(&body, account, assignment)?;
    let binding = norito::encode_canonical(&(body, account.clone(), *assignment))
        .map_err(|_| Error::Enrollment)?;
    if owner.read_optional(ENROLLMENT, binding.len())?.is_none() {
        // Never adopt an orphaned credential. Recheck the binding after a racing create.
        if owner
            .read_optional(CREDENTIAL, CREDENTIAL_SECRET_BYTES)?
            .is_some()
            && owner.read_optional(ENROLLMENT, binding.len())?.is_none()
        {
            return Err(Error::Enrollment);
        }
        create_once(owner, ENROLLMENT, &binding)?;
    }
    if owner.read(ENROLLMENT, binding.len())?.as_slice() != binding {
        return Err(Error::Enrollment);
    }
    if owner
        .read_optional(CREDENTIAL, CREDENTIAL_SECRET_BYTES)?
        .is_none()
    {
        if owner
            .read_optional(REGISTRATION, REGISTRATION_MAX)?
            .is_some()
            || owner.read_optional(INTENT, MAX_INTENT_BYTES)?.is_some()
            || owner
                .read_optional(READY, ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?
                .is_some()
        {
            return Err(Error::Storage);
        }
        let generated = CredentialHandleV1::generate_v1(body).map_err(|_| Error::Preparation)?;
        create_once(owner, CREDENTIAL, generated.export_secret_v1().as_slice())?;
    }
    let secret = owner.read(CREDENTIAL, CREDENTIAL_SECRET_BYTES)?;
    let handle = CredentialHandleV1::import_v1(
        body,
        secret.as_slice().try_into().map_err(|_| Error::Storage)?,
        None,
    )
    .map_err(|_| Error::Enrollment)?;
    drop(secret);
    let instruction = match owner.read_optional(REGISTRATION, REGISTRATION_MAX)? {
        Some(bytes) => norito::decode_canonical(&bytes).map_err(|_| Error::Storage)?,
        None => RegisterParliamentCredentialV1 {
            governance_attempt_id: body.governance_attempt_id,
            election_attempt_id: body.election_attempt_id,
            registration: prepare_registration_with(
                &handle,
                account,
                assignment,
                stop,
                &mut OsEntropy,
                registration_prover,
            )
            .map_err(|_| Error::Preparation)?,
        },
    };
    if instruction.governance_attempt_id != body.governance_attempt_id
        || instruction.election_attempt_id != body.election_attempt_id
        || instruction.registration.commitment != *handle.commitment()
    {
        return Err(Error::Enrollment);
    }
    verify_registration_v1(&body, account, assignment, &instruction.registration)
        .map_err(|_| Error::Enrollment)?;
    Ok(instruction)
}

fn save_registration(
    owner: &PrivateDirectory,
    instruction: &RegisterParliamentCredentialV1,
) -> Result<()> {
    let bytes = norito::encode_canonical(instruction).map_err(|_| Error::Preparation)?;
    if bytes.len() > REGISTRATION_MAX {
        return Err(Error::Preparation);
    }
    confirm(owner, REGISTRATION, &bytes)
}

/// Generate or recover the exact public registration for an authenticated seat.
///
/// # Errors
/// Rejects inconsistent assignments before touching the credential or enrollment record.
/// Refuses corrupt State, entropy or proof failure, and concurrent substitution.
pub fn prepare_enrollment_v1(
    owner: &PrivateDirectory,
    body: BallotBodyContextV1,
    account: &AccountId,
    assignment: &AssignmentId,
) -> Result<RegisterParliamentCredentialV1> {
    let instruction = registration(owner, body, account, assignment, &AtomicBool::new(false))?;
    save_registration(owner, &instruction)?;
    Ok(instruction)
}

/// Begin enrollment in a local, absolute, owner-only seat directory. The caller authenticates
/// the network, account, canonical body frame and 32-byte assignment before calling.
///
/// # Errors
/// Rejects oversized inputs or worker failure. Binding and custody errors surface at finish.
pub fn start_registration_v1(
    path: &str,
    network: &str,
    account: &str,
    body: &[u8],
    assignment: &str,
) -> Result<LocalWalletJobV1> {
    let path = directory(path)?;
    let network = network_id(network)?;
    if body.is_empty()
        || body.len() > BALLOT_CONTEXT_MAX_BYTES_V1
        || account.len() > 4096
        || assignment.len() != 64
        || !assignment
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(Error::Input);
    }
    let (account, body, assignment) = (account.to_owned(), body.to_vec(), assignment.to_owned());
    LocalWalletJobV1::start(move |stop| {
        let account = AccountId::parse_encoded(&account).map_err(|_| Error::Input)?;
        let assignment = AssignmentId::from_hex_str(&assignment).map_err(|_| Error::Input)?;
        let body: BallotBodyContextV1 =
            norito::decode_canonical(&body).map_err(|_| Error::Input)?;
        if network != body.network_id {
            return Err(Error::Enrollment);
        }
        validate_seat(&body, &account, &assignment)?;
        let owner = PrivateDirectory::open_or_create(path)?;
        let instruction = registration(&owner, body, &account, &assignment, stop)?;
        Ok(Pending::Registration(owner, Box::new(instruction)))
    })
}

/// Return the trusted local Norito frame accompanying a completed registration's JSON.
/// The caller must supply the worker's own bytes, never a server response.
///
/// # Errors
/// Refuses malformed, noncanonical or oversized instruction JSON.
pub fn registration_frame_v1(instruction_json: &[u8]) -> Result<Vec<u8>> {
    if instruction_json.len() > 1_048_576 {
        return Err(Error::Input);
    }
    let instruction: RegisterParliamentCredentialV1 =
        norito::json::from_slice(instruction_json).map_err(|_| Error::Input)?;
    if norito::json::to_json(&instruction)
        .map_err(|_| Error::Input)?
        .as_bytes()
        != instruction_json
    {
        return Err(Error::Input);
    }
    let frame = norito::encode_canonical(&instruction).map_err(|_| Error::Input)?;
    if frame.len() > REGISTRATION_MAX {
        return Err(Error::Input);
    }
    Ok(frame)
}

fn now_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Window)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Window)
}

fn checked_board(
    seal: &ParliamentBallotBoardRecordV1,
    current: ParliamentBallotBoardRecordV1,
) -> Result<BallotBoardV1> {
    // A seal may itself already carry a later authenticated lifecycle cut. Never forget
    // an observed opening, successor clock, accepted prefix or closure on a new read.
    if current.context != seal.context
        || current.body_instance_id != seal.body_instance_id
        || current.purpose != seal.purpose
        || current.proposal_content_id != seal.proposal_content_id
        || current.roster_root != seal.roster_root
        || current.registration_mapping_digest != seal.registration_mapping_digest
        || current.sealed_timestamp_ms != seal.sealed_timestamp_ms
        || (seal.opening_at_ms.is_some() && current.opening_at_ms != seal.opening_at_ms)
        || (seal.opening.is_some() && current.opening != seal.opening)
        || (seal.casting_clock.is_some() && current.casting_clock != seal.casting_clock)
        || !current.entries.starts_with(&seal.entries)
        || (seal.closure.is_some() && current.closure != seal.closure)
    {
        return Err(Error::Board);
    }
    BallotBoardV1::restore(current).map_err(|_| Error::Board)
}

/// Check the latest board against an authenticated, previously restored seal.
///
/// # Errors
/// Rejects a substituted or regressed board and any window that is not open.
pub fn checked_open_board_v1(
    seal: &ParliamentBallotBoardRecordV1,
    current: ParliamentBallotBoardRecordV1,
    now: u64,
) -> Result<BallotBoardV1> {
    let board = checked_board(seal, current)?;
    if board.status_at(now) != CastingWindowStatusV1::Open {
        return Err(Error::Window);
    }
    Ok(board)
}

fn check_sizes(seal: &[u8], current: &[u8]) -> Result<()> {
    if [seal, current]
        .iter()
        .any(|bytes| bytes.is_empty() || bytes.len() > BALLOT_BOARD_RECORD_MAX_BYTES_V1)
    {
        return Err(Error::Input);
    }
    Ok(())
}

fn decode_board(network: NetworkId, seal: &[u8], current: &[u8]) -> Result<BallotBoardV1> {
    let seal: ParliamentBallotBoardRecordV1 =
        norito::decode_canonical(seal).map_err(|_| Error::Board)?;
    if seal.context.body_context.network_id != network {
        return Err(Error::Board);
    }
    BallotBoardV1::restore(seal.clone()).map_err(|_| Error::Board)?;
    checked_board(
        &seal,
        norito::decode_canonical(current).map_err(|_| Error::Board)?,
    )
}

fn disclosure(context: &ScopedBallotContextV1) -> String {
    let details = BallotDisclosureV1::for_context_v1(context);
    format!(
        "Network {}\nProposal {}\nBody {:?}\nScope {}\n{}",
        context.network_id(),
        context.context().proposal_digest,
        context.body_context().body_role,
        context.scope(),
        details.render().join("\n")
    )
}

/// Render the full local disclosure for the authenticated seal and whole public board.
/// Reviewing a disclosure does not authorize a choice or require the window to be open.
///
/// # Errors
/// Refuses inconsistent board history, invalid network or malformed frames.
pub fn disclosure_v1(network: &str, seal: &[u8], current: &[u8]) -> Result<String> {
    check_sizes(seal, current)?;
    let board = decode_board(network_id(network)?, seal, current)?;
    Ok(disclosure(board.context()))
}

/// Lock the disclosed choice with create-only publication and confirm the durable bytes.
/// The returned handle never crosses a language boundary.
///
/// # Errors
/// Refuses a foreign credential, a different choice, a stale disclosure or storage failure.
pub fn persist_choice_v1(
    directory: &PrivateDirectory,
    context: &ScopedBallotContextV1,
    choice: BallotChoiceV1,
    acknowledgement: &BallotDisclosureAcknowledgementV1,
) -> Result<CredentialHandleV1> {
    let secret = directory.read(CREDENTIAL, CREDENTIAL_SECRET_BYTES)?;
    let previous = directory.read_optional(INTENT, MAX_INTENT_BYTES)?;
    // Losing the choice record must not permit an existing envelope to be rebound.
    if previous.is_none()
        && directory
            .read_optional(READY, ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?
            .is_some()
    {
        return Err(Error::Choice);
    }
    let mut handle = CredentialHandleV1::import_v1(
        *context.body_context(),
        secret.as_slice().try_into().map_err(|_| Error::Storage)?,
        previous.as_ref().map(|bytes| bytes.as_slice()),
    )
    .map_err(|_| Error::Enrollment)?;
    drop(secret);
    let intent = handle
        .lock_choice_v1(context, choice, acknowledgement)
        .map_err(|_| Error::Choice)?;
    if previous.is_none() {
        let record = Zeroizing::new(intent.record_bytes().map_err(|_| Error::Choice)?);
        create_once(directory, INTENT, &record)?;
    }
    directory.sync()?;
    let record = directory.read(INTENT, MAX_INTENT_BYTES)?;
    handle
        .confirm_choice_persisted_v1(&record)
        .map_err(|_| Error::Choice)?;
    Ok(handle)
}

/// Check a retained envelope against the persisted choice, proof, scope and real stamp.
///
/// # Errors
/// Refuses any mismatch or unverifiable envelope.
pub fn checked_relay_v1(
    bytes: Vec<u8>,
    context: &ScopedBallotContextV1,
    handle: &CredentialHandleV1,
    choice: BallotChoiceV1,
) -> Result<BallotSubmissionV1> {
    let submission = BallotSubmissionV1::relay_v1(bytes).map_err(|_| Error::Choice)?;
    let envelope = submission
        .envelope()
        .envelope()
        .map_err(|_| Error::Choice)?;
    let lock = handle.choice_lock().ok_or(Error::Choice)?;
    if !handle.is_choice_persisted()
        || submission.identity().map_err(|_| Error::Choice)? != lock.identity()
        || envelope.ballot.vote != lock.vote
        || lock.vote != choice
        || !verify_stamp_encoded_v1(
            &envelope.authorization(),
            context.encoded_context(),
            &envelope.ballot.stamp.nonce,
        )
        .map_err(|_| Error::Choice)?
    {
        return Err(Error::Choice);
    }
    verify_ballot_proof_v1(context, &envelope).map_err(|_| Error::Choice)?;
    Ok(submission)
}

/// Durably save the confirmed public submission before its first relay.
///
/// # Errors
/// A conflicting existing envelope or failed readback prevents transmission.
pub fn confirm_submission_v1(owner: &PrivateDirectory, ballot: &BallotSubmissionV1) -> Result<()> {
    confirm(owner, READY, ballot.as_bytes())
}

/// Begin proving a choice using an authenticated local seal and a whole current board.
/// Show the voter the exact result of [`disclosure_v1`] and require an explicit choice
/// (`aye`, `nay` or `abstain`). Repeating a confirmed operation relays identical bytes.
///
/// # Errors
/// Rejects malformed inputs, unacknowledged disclosures, conflicting choices, missing
/// credentials and closed windows. Worker failures surface at finish.
pub fn start_ballot_v1(
    path: &str,
    network: &str,
    seal: &[u8],
    current: &[u8],
    choice: &str,
    acknowledged: &str,
) -> Result<LocalWalletJobV1> {
    let path = directory(path)?;
    let network = network_id(network)?;
    check_sizes(seal, current)?;
    if acknowledged.is_empty() || acknowledged.len() > 4096 {
        return Err(Error::Disclosure);
    }
    let choice = match choice {
        "aye" => BallotChoiceV1::Aye,
        "nay" => BallotChoiceV1::Nay,
        "abstain" => BallotChoiceV1::Abstain,
        _ => return Err(Error::Input),
    };
    let (seal, current, acknowledged) = (seal.to_vec(), current.to_vec(), acknowledged.to_owned());
    LocalWalletJobV1::start(move |stop| {
        let board = decode_board(network, &seal, &current)?;
        let context = board.context();
        if disclosure(context) != acknowledged {
            return Err(Error::Disclosure);
        }
        if board.status_at(now_ms()?) != CastingWindowStatusV1::Open {
            return Err(Error::Window);
        }
        let ack = BallotDisclosureV1::for_context_v1(context)
            .acknowledge(&DisclosureStatementV1::ALL)
            .map_err(|_| Error::Disclosure)?;
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let owner = PrivateDirectory::open(path)?;
        let binding = owner.read(ENROLLMENT, BALLOT_CONTEXT_MAX_BYTES_V1)?;
        let (body, account, assignment): (BallotBodyContextV1, AccountId, AssignmentId) =
            norito::decode_canonical(&binding).map_err(|_| Error::Enrollment)?;
        validate_seat(&body, &account, &assignment)?;
        if &body != context.body_context() {
            return Err(Error::Enrollment);
        }
        let handle = persist_choice_v1(&owner, context, choice, &ack)?;
        let submission = match owner.read_optional(READY, ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)? {
            Some(saved) => checked_relay_v1(saved.to_vec(), context, &handle, choice)?,
            None => prepare_ballot_v1(
                &handle,
                context,
                &ack,
                BallotPreparationOptionsV1::default(),
                stop,
            )
            .map_err(|_| Error::Preparation)?,
        };
        Ok(Pending::Ballot(owner, submission, board.closing_ms()))
    })
}

#[cfg(test)]
mod tests;
