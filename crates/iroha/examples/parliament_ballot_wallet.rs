//! Cast one candidate Parliament ballot with a local credential and the Rust SDK.
//!
//! Run `cargo run --release -p iroha --example parliament_ballot_wallet -- CLIENT.toml WALLET_DIR`.
//! Each credential has one owner-only directory holding its 48-byte exported `credential`
//! and `sealed-board.nrt`, the canonical board record from the wallet's authenticated seal.
//! Keep this directory, including its durable choice, across retries. Use a dedicated ballot
//! connection. This example uses direct transport, which exposes network metadata.
//! The operator driver adds `--resume [PEER_URL]` to retain a confirmed public envelope
//! before dispatch and relay those exact bytes on retry. Each peer must serve the same seal.
//! In resume mode exit 75 means the peer could not confirm handling. Retry after backoff.

use std::{
    io::{self, BufRead, Write},
    process::ExitCode,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use eyre::{Result, bail, ensure, eyre};
use iroha::{
    client::{AnonymousBallotPeerUnavailable, Client},
    config::Config,
    data_model::governance::anonymous_ballot::{
        ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1, BALLOT_BOARD_RECORD_MAX_BYTES_V1, BallotChoiceV1,
        ParliamentBallotBoardRecordV1,
    },
};
use iroha_fs::PrivateDirectory;
use iroha_parliament_ballot::{
    ballot::CastingWindowStatusV1,
    board::BallotBoardV1,
    context::ScopedBallotContextV1,
    wallet::{
        BallotDisclosureAcknowledgementV1, BallotDisclosureV1, BallotPreparationOptionsV1,
        DisclosureStatementV1, JobOutcomeV1,
        local::{
            READY, checked_open_board_v1, checked_relay_v1, confirm_submission_v1,
            persist_choice_v1,
        },
        spawn_ballot_preparation_v1,
    },
};

fn read_choice(
    context: &ScopedBallotContextV1,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(BallotChoiceV1, BallotDisclosureAcknowledgementV1)> {
    let disclosure = BallotDisclosureV1::for_context_v1(context);
    writeln!(
        output,
        "Proposal digest {}",
        hex::encode(context.context().proposal_digest.as_bytes())
    )?;
    writeln!(
        output,
        "Body {:?}, scope {}",
        context.body_context().body_role,
        hex::encode(context.scope().as_bytes())
    )?;
    for statement in disclosure.render() {
        writeln!(output, "{statement}")?;
    }
    writeln!(
        output,
        "To acknowledge these statements and lock your choice, type aye, nay, or abstain."
    )?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    let choice = match answer.trim_end() {
        "aye" => BallotChoiceV1::Aye,
        "nay" => BallotChoiceV1::Nay,
        "abstain" => BallotChoiceV1::Abstain,
        _ => bail!("ballot cancelled before locking a choice"),
    };
    Ok((choice, disclosure.acknowledge(&DisclosureStatementV1::ALL)?))
}

fn relay_exit(result: Result<()>, resume: bool) -> Result<ExitCode> {
    match result {
        Ok(()) => {
            println!("Peer returned 202. Confirm inclusion from the whole public board.");
            Ok(ExitCode::SUCCESS)
        }
        Err(error) if resume && error.is::<AnonymousBallotPeerUnavailable>() => {
            eprintln!("Ballot peer unavailable. Recheck inclusion before retrying.");
            Ok(ExitCode::from(75))
        }
        Err(error) => Err(error),
    }
}

// Consent, proving, mining and durable publication can each outlast the current
// window. Never publish or dispatch after a closing time we already know.
fn check_window(board: &BallotBoardV1, now: SystemTime) -> Result<()> {
    let now_ms = now.duration_since(UNIX_EPOCH)?.as_millis().try_into()?;
    ensure!(
        board.status_at(now_ms) == CastingWindowStatusV1::Open,
        "casting window closed before submission"
    );
    Ok(())
}

fn main() -> Result<ExitCode> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [config_path, directory_path, extra @ ..] = args.as_slice() else {
        bail!("usage: parliament_ballot_wallet CLIENT.toml WALLET_DIR [--resume [PEER_URL]]");
    };
    let mut config = Config::load_file(config_path)?;
    let resume = match extra {
        [] => false,
        [flag] if flag == "--resume" => true,
        [flag, peer] if flag == "--resume" => {
            config.torii_api_url = peer
                .to_str()
                .ok_or_else(|| eyre!("invalid peer URL"))?
                .parse()?;
            true
        }
        _ => bail!("expected --resume with at most one public peer URL"),
    };
    Client::validate_anonymous_ballot_endpoint(&config.torii_api_url)?;
    config.basic_auth = None;
    // Isolate the connection pool from seat registration. The SDK also omits all
    // configured headers on both whole-record reads and the ballot POST.
    let mut builder = Client::builder(config).api_token(None);
    builder.headers.clear();
    let client = builder.build()?;
    let directory = PrivateDirectory::open(directory_path)?;
    let result = cast(
        &client,
        &directory,
        &mut io::stdin().lock(),
        &mut io::stderr(),
        BallotPreparationOptionsV1::default(),
        resume,
    );
    relay_exit(result, resume)
}

fn cast(
    client: &Client,
    directory: &PrivateDirectory,
    input: &mut impl BufRead,
    output: &mut impl Write,
    options: BallotPreparationOptionsV1,
    resume: bool,
) -> Result<()> {
    let bytes = directory.read("sealed-board.nrt", BALLOT_BOARD_RECORD_MAX_BYTES_V1)?;
    let seal: ParliamentBallotBoardRecordV1 = norito::decode_canonical(&bytes)?;
    let sealed = BallotBoardV1::restore(seal.clone())?;
    ensure!(
        sealed.context().network_id() == client.network_id(),
        "the authenticated seal belongs to another network"
    );
    let current = client.anonymous_ballot_board(sealed.scope())?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let board = checked_open_board_v1(&seal, norito::decode_canonical(&current)?, now_ms)?;
    let (choice, acknowledgement) = read_choice(board.context(), input, output)?;
    let handle = persist_choice_v1(directory, board.context(), choice, &acknowledgement)?;
    if resume
        && let Some(bytes) =
            directory.read_optional(READY, ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?
    {
        let submission = checked_relay_v1(bytes.to_vec(), board.context(), &handle, choice)?;
        writeln!(
            output,
            "Type submit to relay the saved ballot, or cancel to stop."
        )?;
        output.flush()?;
        let mut answer = String::new();
        input.read_line(&mut answer)?;
        ensure!(answer.trim_end() == "submit", "relay cancelled");
        check_window(&board, SystemTime::now())?;
        return client.submit_anonymous_ballot(submission.envelope());
    }
    let job = spawn_ballot_preparation_v1(
        &handle,
        Arc::clone(board.context()),
        &acknowledgement,
        options,
    )?;
    writeln!(
        output,
        "Preparing the proof and stamp. Type submit to send when ready, or cancel to discard."
    )?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    if answer.trim_end() != "submit" {
        // Dropping the job requests cancellation, joins and discards any completed proof.
        drop(job);
        bail!("preparation cancelled; the durable choice is retained");
    }
    let submission = match job.finish() {
        JobOutcomeV1::Published(submission) => submission,
        JobOutcomeV1::Failed(error) => return Err(error.into()),
        JobOutcomeV1::Discarded(_) => bail!("ballot preparation was cancelled"),
        JobOutcomeV1::WorkerPanicked => return Err(eyre!("ballot preparation worker failed")),
    };
    if resume {
        check_window(&board, SystemTime::now())?;
        confirm_submission_v1(directory, &submission)?;
    }
    check_window(&board, SystemTime::now())?;
    client.submit_anonymous_ballot(submission.envelope())
}

#[cfg(test)]
mod tests {
    use iroha::data_model::governance::anonymous_ballot::{BallotScopeV1, NullifierV1};
    use iroha::http::{HttpTransport, Method, Response, TransportFuture, TransportRequest};
    use iroha_fs::PublishMode;
    use iroha_parliament_ballot::ballot::{
        AdmissionScopeV1, AdmissionStateV1, precheck_admission_v1,
    };
    use iroha_parliament_ballot::wallet::{
        CREDENTIAL_SECRET_BYTES, CredentialHandleV1, local::INTENT,
    };
    use std::{
        num::NonZeroUsize,
        path::Path,
        sync::{
            OnceLock,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use super::*;
    use iroha::data_model::{
        NetworkId,
        block::BlockHeader,
        governance::{
            GovernanceAnchorV1,
            anonymous_ballot::{
                BallotBodyContextV1, Digest512, FrozenParliamentAttemptPolicyV1,
                ParliamentBallotParametersV1, ParliamentBallotPurposeV1,
                ParliamentCandidateTestingPolicyV1, ParliamentLifecycleParametersV1,
                ProofProfileIdV1, SealedCredentialListV1,
            },
            types::{
                BodyElectionAttemptId, BodyInstanceId, GovernanceAttemptId, ParliamentBody,
                ProposalContentId, RiskTierV1,
            },
        },
        prelude::{Hash, HashOf},
    };
    use iroha_parliament_ballot::{context::build_context_v1, inputs::body_digest_v1};

    fn seal() -> ParliamentBallotBoardRecordV1 {
        static RECORD: OnceLock<ParliamentBallotBoardRecordV1> = OnceLock::new();
        RECORD
            .get_or_init(|| {
                let body = BallotBodyContextV1 {
                    network_id: NetworkId::from_genesis_hash(
                        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x77; 32])),
                    ),
                    governance_attempt_id: GovernanceAttemptId::new([1; 32]),
                    election_attempt_id: BodyElectionAttemptId::new([2; 32]),
                    body_role: ParliamentBody::PolicyJury,
                };
                let commitments = (1..=3)
                    .map(|n| {
                        *CredentialHandleV1::import_v1(body, &[n; CREDENTIAL_SECRET_BYTES], None)
                            .expect("credential")
                            .commitment()
                    })
                    .collect();
                let list = SealedCredentialListV1::from_unsorted(
                    ProofProfileIdV1::V1,
                    body_digest_v1(&body).expect("digest"),
                    commitments,
                )
                .expect("list");
                let policy = FrozenParliamentAttemptPolicyV1::freeze_v1(
                    &[ParliamentBody::PolicyJury, ParliamentBody::ConfirmationJury],
                    &ParliamentLifecycleParametersV1::default(),
                    Some(&ParliamentBallotParametersV1::default()),
                    1000,
                    3600,
                )
                .expect("attempt")
                .ballot_policy(RiskTierV1::Standard, body.body_role)
                .expect("policy");
                ParliamentBallotBoardRecordV1 {
                    purpose: ParliamentBallotPurposeV1::CandidateTesting(
                        ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
                    ),
                    context: build_context_v1(body, Digest512::new([3; 64]), &list, policy)
                        .expect("context"),
                    body_instance_id: BodyInstanceId::new([4; 32]),
                    proposal_content_id: ProposalContentId::new([5; 32]),
                    roster_root: Digest512::new([6; 64]),
                    registration_mapping_digest: Digest512::new([7; 64]),
                    sealed_timestamp_ms: 1000,
                    opening_at_ms: None,
                    opening: None,
                    casting_clock: None,
                    entries: vec![],
                    closure: None,
                }
            })
            .clone()
    }

    #[test]
    fn board_requires_the_authenticated_seal_and_an_open_window() {
        let sealed = seal();
        assert!(checked_open_board_v1(&sealed, sealed.clone(), 0).is_err());
        let mut opened = sealed.clone();
        let at = sealed.sealed_timestamp_ms + sealed.context.policy.binding.vote_notice_ms;
        opened.opening_at_ms = Some(at);
        opened.opening = Some(GovernanceAnchorV1 {
            height: 10,
            position: 0,
            timestamp_ms: at,
        });
        let bytes = norito::core::to_bytes_bounded(&opened, BALLOT_BOARD_RECORD_MAX_BYTES_V1)
            .expect("Torii board response");
        let decoded = norito::decode_canonical(&bytes).expect("decode Torii frame");
        let mut board = checked_open_board_v1(&sealed, decoded, at).expect("open board");
        board.establish_casting_clock(11, at).expect("clock");
        let closing = board.closing_ms().unwrap();
        let time = |ms| UNIX_EPOCH + std::time::Duration::from_millis(ms);
        check_window(&board, time(closing - 1)).expect("still open");
        assert!(check_window(&board, time(closing)).is_err());
        assert!(check_window(&board, time(closing + 1)).is_err());
        opened.context.list_digest = Digest512::new([0; 64]);
        assert!(checked_open_board_v1(&sealed, opened.clone(), at).is_err());
        // Even matching expected bytes must pass the protocol's recomputation.
        assert!(checked_open_board_v1(&opened, opened.clone(), at).is_err());
    }

    #[test]
    fn local_acknowledgement_and_durable_intent_survive_restart() {
        let board = BallotBoardV1::restore(seal()).expect("seal");
        let context = board.context();
        assert!(read_choice(context, &mut &b""[..], &mut Vec::new()).is_err());
        let mut output = Vec::new();
        let (choice, acknowledgement) =
            read_choice(context, &mut &b"aye\n"[..], &mut output).expect("acknowledged choice");
        let text = String::from_utf8(output).expect("disclosure");
        for statement in BallotDisclosureV1::for_context_v1(context).render() {
            assert!(text.contains(&statement));
        }
        let temp = tempfile::tempdir().expect("temp");
        let path = temp.path().join("credential-owner");
        let owner = PrivateDirectory::open_or_create(&path).expect("private directory");
        owner
            .write_atomic(
                "credential",
                &[1; CREDENTIAL_SECRET_BYTES],
                PublishMode::CreateNew,
            )
            .expect("credential");
        let handle =
            persist_choice_v1(&owner, context, choice, &acknowledgement).expect("new lock");
        assert!(handle.is_choice_persisted());
        drop(owner);
        let owner = PrivateDirectory::open(&path).expect("re-open");
        assert_eq!(
            persist_choice_v1(&owner, context, choice, &acknowledgement)
                .expect("retry")
                .choice_lock(),
            handle.choice_lock()
        );
        assert!(persist_choice_v1(&owner, context, BallotChoiceV1::Nay, &acknowledgement).is_err());
        owner
            .write_atomic(INTENT, b"truncated", PublishMode::Replace)
            .expect("corrupt test record");
        assert!(persist_choice_v1(&owner, context, choice, &acknowledgement).is_err());
    }

    #[derive(Clone, Debug)]
    struct Peer {
        opened: BallotBoardV1,
        handled: Arc<AtomicUsize>,
        expected: Option<Vec<u8>>,
    }

    impl AdmissionStateV1 for Peer {
        fn network_id(&self) -> NetworkId {
            *self.opened.context().network_id()
        }

        fn scope(&self, scope: &BallotScopeV1) -> Option<AdmissionScopeV1> {
            (scope == self.opened.scope()).then(|| AdmissionScopeV1 {
                context: Arc::clone(self.opened.context()),
                window: self
                    .opened
                    .status_at(self.opened.opening().unwrap().timestamp_ms),
            })
        }

        fn nullifier_committed(&self, _: &BallotScopeV1, _: &NullifierV1) -> bool {
            false
        }

        fn verified_pending_holder(&self, _: &BallotScopeV1, _: &NullifierV1) -> bool {
            self.handled.load(Ordering::SeqCst) > 0
        }
    }

    impl HttpTransport for Peer {
        fn isolated_ballot_transport(&self) -> Option<Arc<dyn HttpTransport>> {
            Some(Arc::new(self.clone()))
        }

        fn send_blocking(&self, request: TransportRequest) -> Result<Response<Vec<u8>>> {
            let board = &self.opened;
            ensure!(
                request
                    .headers
                    .iter()
                    .all(|(k, _)| matches!(k.as_str(), "accept" | "content-type")),
                "unexpected request headers"
            );
            match request.method {
                Method::GET => {
                    ensure!(
                        request.url.path()
                            == format!("/v1/gov/anonymous-ballots/boards/{}", board.scope()),
                        "wrong board read"
                    );
                    Ok(Response::builder()
                        .status(200)
                        .body(norito::core::to_bytes_bounded(
                            &self.opened.record(),
                            BALLOT_BOARD_RECORD_MAX_BYTES_V1,
                        )?)?)
                }
                Method::POST => {
                    ensure!(
                        request.url.path() == "/v1/gov/anonymous-ballots",
                        "wrong submit route"
                    );
                    if let Some(expected) = &self.expected {
                        ensure!(
                            request.body.as_slice() == expected,
                            "relay changed the saved ballot"
                        );
                    }
                    let ballot = precheck_admission_v1(&request.body, self)?.verify_proof()?;
                    ballot.recheck(self)?;
                    ensure!(
                        ballot.envelope().ballot.vote == BallotChoiceV1::Aye,
                        "wrong choice"
                    );
                    self.handled.fetch_add(1, Ordering::SeqCst);
                    Ok(Response::builder().status(202).body(vec![])?)
                }
                _ => bail!("unexpected method"),
            }
        }
        fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
            Box::pin(async move { self.send_blocking(request) })
        }
    }

    fn wallet_with_peer(temp: &tempfile::TempDir) -> Result<(Client, PrivateDirectory, Arc<Peer>)> {
        peer_for_seal(temp, seal(), 1, None)
    }

    fn peer_for_seal(
        temp: &tempfile::TempDir,
        sealed: ParliamentBallotBoardRecordV1,
        credential: u8,
        expected: Option<Vec<u8>>,
    ) -> Result<(Client, PrivateDirectory, Arc<Peer>)> {
        let owner = PrivateDirectory::open_or_create(temp.path().join("wallet"))?;
        owner.write_atomic(
            "sealed-board.nrt",
            &norito::encode_canonical(&sealed)?,
            PublishMode::CreateNew,
        )?;
        owner.write_atomic(
            "credential",
            &[credential; CREDENTIAL_SECRET_BYTES],
            PublishMode::CreateNew,
        )?;
        let config_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../defaults/client.toml");
        let mut config = Config::load_file(config_path)?;
        config.network_id = sealed.context.body_context.network_id;
        let mut opened = sealed;
        let at = opened.sealed_timestamp_ms + opened.context.policy.binding.vote_notice_ms;
        opened.opening_at_ms = Some(at);
        opened.opening = Some(GovernanceAnchorV1 {
            height: 8,
            position: 0,
            timestamp_ms: at,
        });
        let peer = Arc::new(Peer {
            opened: BallotBoardV1::restore(opened)?,
            handled: Arc::new(AtomicUsize::new(0)),
            expected,
        });
        let mut builder = Client::builder(config).api_token(None);
        builder.headers.clear();
        let client = builder.http_transport(peer.clone()).build()?;
        Ok((client, owner, peer))
    }

    #[test]
    fn resume_defers_only_peer_failures() -> Result<()> {
        let unavailable = || Err(AnonymousBallotPeerUnavailable::Transport.into());
        assert_eq!(relay_exit(unavailable(), true)?, ExitCode::from(75));
        assert!(relay_exit(unavailable(), false).is_err());
        assert!(relay_exit(Err(eyre!("relay cancelled")), true).is_err());
        assert_eq!(relay_exit(Ok(()), true)?, ExitCode::SUCCESS);
        Ok(())
    }

    #[test]
    fn retained_envelope_requires_a_matching_credential_choice_and_valid_stamp() -> Result<()> {
        let vectors = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/governance/anonymous_ballot_http_v1");
        let board = BallotBoardV1::restore(norito::decode_canonical(&std::fs::read(
            vectors.join("board.nrt"),
        )?)?)?;
        let bytes = std::fs::read(vectors.join("ballot.nrt"))?;
        let context = board.context();
        let acknowledgement =
            BallotDisclosureV1::for_context_v1(context).acknowledge(&DisclosureStatementV1::ALL)?;
        let choice = BallotChoiceV1::Aye;
        let mut handle = CredentialHandleV1::import_v1(
            *context.body_context(),
            &[0x40; CREDENTIAL_SECRET_BYTES],
            None,
        )?;
        assert!(checked_relay_v1(bytes.clone(), context, &handle, choice).is_err());
        let record = handle
            .lock_choice_v1(context, choice, &acknowledgement)?
            .record_bytes()?;
        handle.confirm_choice_persisted_v1(&record)?;
        let valid = checked_relay_v1(bytes.clone(), context, &handle, choice)?;
        assert_eq!(valid.as_bytes(), bytes);
        assert!(checked_relay_v1(bytes.clone(), context, &handle, BallotChoiceV1::Nay).is_err());
        let mut modified = valid.envelope().envelope()?;
        modified.ballot.stamp.nonce =
            iroha::data_model::governance::anonymous_ballot::AdmissionNonceV1::new([0; 32]);
        let modified = iroha::data_model::governance::anonymous_ballot::CanonicalAnonymousBallotEnvelopeV1::from_envelope(&modified)?;
        assert!(checked_relay_v1(modified.as_bytes().to_vec(), context, &handle, choice).is_err());
        Ok(())
    }

    #[test]
    fn cancellation_keeps_the_confirmed_envelope_for_an_exact_relay_after_restart() -> Result<()> {
        let vectors = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/governance/anonymous_ballot_http_v1");
        let mut sealed: ParliamentBallotBoardRecordV1 =
            norito::decode_canonical(&std::fs::read(vectors.join("board.nrt"))?)?;
        sealed.opening_at_ms = None;
        sealed.opening = None;
        sealed.casting_clock = None;
        sealed.entries.clear();
        sealed.closure = None;
        let bytes = std::fs::read(vectors.join("ballot.nrt"))?;
        let temp = tempfile::tempdir()?;
        let (client, owner, peer) = peer_for_seal(&temp, sealed, 0x40, Some(bytes.clone()))?;
        let context = peer.opened.context();
        let acknowledgement =
            BallotDisclosureV1::for_context_v1(context).acknowledge(&DisclosureStatementV1::ALL)?;
        persist_choice_v1(&owner, context, BallotChoiceV1::Aye, &acknowledgement)?;
        owner.write_atomic(READY, &bytes, PublishMode::CreateNew)?;
        owner.sync()?;
        drop(owner);
        let relay = |mut input: &[u8]| {
            cast(
                &client,
                &PrivateDirectory::open(temp.path().join("wallet"))?,
                &mut input,
                &mut Vec::new(),
                BallotPreparationOptionsV1::default(),
                true,
            )
        };
        assert!(relay(b"nay\nsubmit\n").is_err());
        assert!(
            relay(b"aye\ncancel\n")
                .unwrap_err()
                .to_string()
                .contains("relay cancelled")
        );
        assert_eq!(peer.handled.load(Ordering::SeqCst), 0);
        relay(b"aye\nsubmit\n")?;
        assert_eq!(peer.handled.swap(0, Ordering::SeqCst), 1);
        // The previous pending entry disappeared without a committed ballot.
        relay(b"aye\nsubmit\n")?;
        assert_eq!(peer.handled.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn cancellation_joins_the_job_without_posting_or_losing_the_choice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (client, owner, peer) = wallet_with_peer(&temp)?;
        assert!(
            cast(
                &client,
                &owner,
                &mut &b"aye\ncancel\n"[..],
                &mut Vec::new(),
                BallotPreparationOptionsV1 {
                    stamp_threads: NonZeroUsize::MIN
                },
                true
            )
            .is_err()
        );
        assert_eq!(peer.handled.load(Ordering::SeqCst), 0);
        assert!(owner.read_optional(INTENT, 4096)?.is_some());
        assert!(
            owner
                .read_optional(READY, ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?
                .is_none()
        );
        Ok(())
    }

    #[test]
    #[ignore = "mines a fresh 28-bit admission stamp with production entropy"]
    fn whole_board_to_durable_choice_to_verified_submission() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (client, owner, peer) = wallet_with_peer(&temp)?;
        cast(
            &client,
            &owner,
            &mut &b"aye\nsubmit\n"[..],
            &mut Vec::new(),
            BallotPreparationOptionsV1 {
                stamp_threads: NonZeroUsize::new(4).unwrap(),
            },
            true,
        )?;
        assert_eq!(peer.handled.load(Ordering::SeqCst), 1);
        Ok(())
    }
}
