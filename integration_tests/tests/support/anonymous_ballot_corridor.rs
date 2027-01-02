//! A post-activation candidate vote on the same four disposable validators and their retained stores.

use std::{
    collections::BTreeMap,
    io::Write as _,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eyre::{Context as _, Result, ensure, eyre};
use iroha::{
    blocking::Client,
    client::TransactionFinalityFailure,
    crypto::{Algorithm, ExposedPrivateKey, KeyPair},
    data_model::prelude::*,
};
use iroha_core::governance::parliament_anonymous::{
    AnonymousAttemptRejectionV1, AnonymousGenerationStatusV1, AnonymousParliamentAttemptStateV1,
};
use iroha_data_model::{
    block::{consensus::SumeragiRootScope, execution_output::ExecutionOutputV1},
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::*,
        types::{
            DeliberationPhaseV1, GovernanceAttemptId, ParliamentBody, ParliamentSeatAssignmentV1,
            ProposalKind,
        },
    },
    isi::governance::{
        ParliamentEndorsePublicFindingV1, ParliamentInvitationDecisionV1,
        ParliamentRecordInvitationResponseV1, RegisterCitizen,
    },
    parameter::{
        Parameter,
        system::{SumeragiNposParameters, SumeragiParameter},
    },
    runtime::lifecycle::RuntimeUpgradeActionV1,
    sumeragi_finality::SumeragiFinalityVerifier,
    transaction::error::TransactionRejectionReason,
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer};
use iroha_test_samples::ALICE_ID;
use rand::seq::SliceRandom as _;

use super::harness;

#[cfg(all(test, unix))]
use iroha_core::smartcontracts::isi::sorafs_provider_admission::test_fixture::key;
#[cfg(unix)]
use iroha_model_base::peer::PeerId;
#[cfg(unix)]
use iroha_test_network::read_on_dedicated_thread;
#[cfg(unix)]
#[path = "../sora_parliament_finality.rs"]
mod finality;
#[cfg(unix)]
#[path = "../kagemusha_network_setup/provisioning.rs"]
mod provisioning;

#[cfg(unix)]
const VALIDATOR_COUNT: usize = 4;
#[cfg(unix)]
const OPERATION_TIMEOUT: Duration = Duration::from_secs(240);
const EPOCH_BLOCKS: u64 = 8;
const CITIZENS: usize = 24;
const POLICY: ParliamentBody = ParliamentBody::PolicyJury;
const BLOCK_CADENCE_MS: u64 = 800;
// Reserve time in the signed fixture for two fresh stamp searches, a relay and a
// four-validator restart. A block committed during catch-up can already close
// an expired ballot, in which case the open-board check must still fail.
const CASTING_WINDOW_MS: u64 = 30 * 60_000;
const INVITATION_MS: u64 = 10 * 60_000;

fn citizen(index: usize) -> Result<KeyPair> {
    Ok(KeyPair::try_from_seed(
        format!("anonymous-four-peer-voter-{index}").into_bytes(),
        Algorithm::Ed25519,
    )?)
}

fn ballot_parameters() -> ParliamentBallotParametersV1 {
    // Only one attempt is outstanding. Two default reservations at an 800 ms cadence
    // leave 2,249 blocks after the casting clock for the full 1,000-seat commitment.
    ParliamentBallotParametersV1 {
        vote_notice_ms: 0,
        casting_window_ms: CASTING_WINDOW_MS,
        max_nonterminal_attempts: 1,
        ..Default::default()
    }
}

#[test]
fn disposable_window_keeps_the_full_reservation_and_stamp() -> Result<()> {
    let parameters = ballot_parameters();
    let capacity = parameters.validate(BLOCK_CADENCE_MS)?;
    assert_eq!(parameters.stamp_difficulty_bits, 28);
    assert_eq!(capacity.ballots_per_block, 2);
    assert_eq!(
        (capacity.opportunities, capacity.capacity, capacity.required),
        (2_249, 4_498, 1_000)
    );
    // At a 3,600 ms cadence only 499 opportunities remain.
    assert!(parameters.validate(3_600).is_err());
    let shorter = ParliamentBallotParametersV1 {
        casting_window_ms: 720_000,
        ..parameters
    };
    let capacity = shorter.validate(BLOCK_CADENCE_MS)?;
    assert_eq!(
        (capacity.opportunities, capacity.capacity, capacity.required),
        (899, 1_798, 1_000)
    );
    // At 1,440 ms there would be only 499 opportunities for 1,000 ballots.
    assert!(shorter.validate(1_440).is_err());
    Ok(())
}

/// Commit finite windows in the positive disposable network's original genesis, and the candidate
/// policy if the ballots of this network are `testing` ones.
pub(super) fn genesis(mut builder: NetworkBuilder, testing: bool) -> Result<NetworkBuilder> {
    let mut lifecycle = ParliamentLifecycleParametersV1::default();
    for sizing in &mut lifecycle.body_sizes {
        sizing.target_seats = 3;
        sizing.alternate_cap = 0;
    }
    lifecycle.lifecycle = FrozenLifecyclePolicyV1 {
        qualification_window_ms: 1,
        invitation_window_ms: INVITATION_MS,
        orientation_window_ms: 1,
        evidence_window_ms: 1,
        questions_window_ms: 1,
        responses_window_ms: 1,
        deliberation_window_ms: 1,
        public_finding_window_ms: 5 * 60_000,
        enactment_delay_ms: 1,
    };
    let ballot = ballot_parameters();
    ballot.validate(BLOCK_CADENCE_MS)?;
    // Freeze the native beacon cadence in both of its original genesis commitments.
    let mut npos = SumeragiNposParameters::default();
    npos.epoch_length_blocks = NonZeroU64::new(EPOCH_BLOCKS).expect("positive epoch");
    npos.evidence_horizon_blocks = EPOCH_BLOCKS * 2;
    npos.slashing_delay_blocks = EPOCH_BLOCKS;
    npos.validate()
        .map_err(|e| eyre!("invalid four-peer native epoch: {e}"))?;
    builder = builder
        .with_block_cadence(Duration::from_millis(BLOCK_CADENCE_MS))
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )));
    let policy = ParliamentCandidateTestingPolicyV1::CANDIDATE_V1.to_custom_parameter()?;
    for value in testing.then_some(policy).into_iter().chain([
        lifecycle.to_custom_parameter()?,
        ballot.to_custom_parameter()?,
    ]) {
        builder = builder.with_genesis_instruction(SetParameter::new(Parameter::Custom(value)));
    }
    let escrow = AccountId::new(citizen(CITIZENS)?.public_key().clone());
    let xor = SumeragiNposParameters::default().xor_asset_definition_id;
    builder = builder
        .with_genesis_instruction(Register::account(Account::new(escrow.clone())))
        .with_config_layer(move |cfg| {
            cfg.write(["gov", "citizenship_asset_id"], xor.to_string())
                .write(["gov", "citizenship_escrow_account"], escrow.to_string());
        });
    for index in 0..CITIZENS {
        builder = builder.with_genesis_instruction(Register::account(Account::new(
            AccountId::new(citizen(index)?.public_key().clone()),
        )));
    }
    Ok(builder)
}

/// Start at H1 and finish the original validators' real genesis ceremony before any proposal.
/// Keep the returned seat owners alive across every subsequent stop and restart.
#[cfg(unix)]
pub(super) fn start_provisioned(
    builder: NetworkBuilder,
    context: &str,
    testing: bool,
) -> Result<(
    integration_tests::sandbox::SerializedNetwork,
    tokio::runtime::Runtime,
    iroha_test_network::DisposableGenesisDkgOutput,
)> {
    let parent = std::env::var("TEST_NETWORK_TMP_DIR").wrap_err(
        "set TEST_NETWORK_TMP_DIR to a private disposable directory outside the checkout",
    )?;
    let private = PrivateDirectory::open(&parent)?;
    ensure!(
        private.path().canonicalize()? == Path::new(&parent)
            && !private.path().starts_with(iroha_test_network::repo_root()),
        "native network custody needs a canonical directory outside the checkout"
    );
    for variable in [
        "TEST_NETWORK_BIN_IROHAD",
        "TEST_NETWORK_BIN_IROHA",
        "TEST_NETWORK_BIN_IROHAD_TAIRA",
        "TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER",
    ] {
        let path = std::env::var_os(variable)
            .ok_or_else(|| eyre!("set {variable} to the matching prebuilt executable"))?;
        ensure!(
            Path::new(&path).is_absolute() && Path::new(&path).is_file(),
            "invalid {variable}"
        );
    }
    let _descriptors = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    iroha_test_network::init_instruction_registry();
    let owner = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)?;
    let fees = AssetId::new(
        SumeragiNposParameters::default().xor_asset_definition_id,
        AccountId::new(owner.public_key().clone()),
    );
    // The normal bootstrap funds Alice and the validators, but the ceremony carriers
    // and the quorum-authorized H5 installation are submitted by the genesis owner.
    let builder = genesis(builder, testing)?
        .with_genesis_keypair(owner.clone())
        .with_genesis_post_bootstrap_isi(vec![Mint::asset_quantity(1_000_000u32, fees).into()]);
    // Keep the network and its runtime in field order, including on early errors.
    // SerializedNetwork needs the live runtime to drain the seat brokers on drop.
    let started = integration_tests::sandbox::start_network_blocking_or_skip(builder, context)?
        .ok_or_else(|| eyre!("native beacon provisioning requires real localhost sockets"))?;
    let (network, runtime) = &started;
    private.revalidate()?;
    ensure!(
        network.env_dir().parent() == Some(private.path()),
        "native network directory differs from the selected private parent"
    );
    ensure!(
        network.validators().len() == VALIDATOR_COUNT
            && network.peers().len() == VALIDATOR_COUNT
            && network.peers().iter().all(|peer| peer
                .api_address()
                .to_string()
                .parse::<std::net::SocketAddr>()
                .is_ok_and(|a| a.ip().is_loopback())),
        "native beacon ceremony requires four disposable localhost validators"
    );
    eprintln!("BALLOT_STAGE stage=native_genesis validators=4 height=1");
    let audit = PrivateDirectory::open_or_create(network.env_dir().join("beacon-public"))?;
    let dkg = provisioning::provision(network, runtime, audit.path(), &owner)?;
    eprintln!("BALLOT_STAGE stage=native_install validators=4 height=5");
    // Cross the first boundary after broker restart before deriving the signed
    // plan's expiry from a block timestamp. The H5 clock predates that restart.
    verify_first_pulse(network, runtime, &dkg, context)?;
    Ok((started.0, started.1, dkg))
}

/// Native DKG workers require Unix inherited descriptors and private broker endpoints.
#[cfg(not(unix))]
pub(super) fn start_provisioned(
    _: NetworkBuilder,
    _: &str,
    _: bool,
) -> Result<(
    integration_tests::sandbox::SerializedNetwork,
    tokio::runtime::Runtime,
    (),
)> {
    Err(eyre!("native beacon provisioning requires Unix"))
}

#[cfg(unix)]
#[test]
#[ignore = "requires the matching daemon, CLI, native DKG worker and disposable broker on loopback"]
fn four_validators_publish_a_native_pulse_before_anonymous_activation() -> Result<()> {
    let label = "governed_activation_anonymous_native_beacon";
    let (network, runtime, _dkg) = start_provisioned(super::builder(label)?, label, true)?;
    runtime.block_on(network.shutdown_and_release());
    Ok(())
}

#[cfg(unix)]
fn verify_first_pulse(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    dkg: &iroha_test_network::DisposableGenesisDkgOutput,
    label: &str,
) -> Result<()> {
    use iroha_core::beacon::{
        GlobalThresholdBeaconSessionBindingV1, global_threshold_beacon_npos_successor_seed_v1,
        validate_global_threshold_beacon_session_v1,
        verify_finalized_global_threshold_beacon_pulse_v1,
    };
    let founded = harness::runtime_view(&network.peers()[0])?;
    ensure!(
        founded.records.is_empty(),
        "DKG scheduled a runtime upgrade"
    );
    let session = dkg.public_session.record();
    let binding = GlobalThresholdBeaconSessionBindingV1 {
        network_id: network.network_id(),
        session_id: session.session_id,
        roster_hash: session.roster_hash,
        transcript_hash: session.transcript_hash,
    };
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    let validated = validate_global_threshold_beacon_session_v1(session, &binding, &budget)?;
    let pulse_height = EPOCH_BLOCKS - 1;
    harness::carry_to_height(network, &network.client(), EPOCH_BLOCKS + 1, label)?;
    let mut decision = None;
    for peer in network.peers() {
        let client = peer.client();
        let (_, block) =
            runtime.block_on(finality::certified_block(network, &client, pulse_height))?;
        let pulse = block
            .commitment()
            .beacon
            .as_ref()
            .ok_or_else(|| eyre!("missing mandatory native pulse"))?;
        let (anchor, context) = runtime.block_on(finality::certified_pulse_context(
            network,
            &client,
            pulse_height,
            pulse,
        ))?;
        verify_finalized_global_threshold_beacon_pulse_v1(&validated, pulse, anchor, &context)?;
        let (_, next) = runtime.block_on(finality::certified_block(
            network,
            &client,
            EPOCH_BLOCKS + 1,
        ))?;
        let epoch = &next.commitment().schedule.current;
        ensure!(
            pulse.height == pulse_height
                && pulse.round == 0
                && epoch.authorization.epoch == 1
                && epoch.leader_seed
                    == global_threshold_beacon_npos_successor_seed_v1(pulse, EPOCH_BLOCKS, 1),
            "native pulse did not select the first successor epoch"
        );
        let observed = (block.block().hash(), next.block().hash());
        ensure!(
            *decision.get_or_insert(observed) == observed,
            "validators disagree on the certified pulse or its successor"
        );
        let view = harness::runtime_view(peer)?;
        ensure!(
            view.selection_id_hex == founded.selection_id_hex && view.records.is_empty(),
            "native beacon provisioning must not activate any runtime family"
        );
    }
    eprintln!("BALLOT_STAGE stage=pulse_verified validators=4 height={pulse_height}");
    Ok(())
}

/// A remote coordinator can report global finality ahead of the observation peer.
/// Fence dependent reads and subsequent signers' fee quotes on local State application.
fn submit_and_observe(
    network: &Network,
    client: &Client,
    instruction: InstructionBox,
) -> Result<()> {
    let height = harness::submit_applied(client, instruction)?;
    harness::await_height_on_every_peer(network, height)
}

fn fund_citizens(network: &Network) -> Result<BTreeMap<AccountId, Client>> {
    let admin = network.client();
    let asset = AssetId::new(
        SumeragiNposParameters::default().xor_asset_definition_id,
        ALICE_ID.clone(),
    );
    let bond = iroha_config::parameters::defaults::governance::citizenship_bond_amount();
    let allocation = bond.try_add(&Quantity::from(10_000u32))?;
    let mut citizens = BTreeMap::new();
    for index in 0..CITIZENS {
        let key = citizen(index)?;
        let owner = AccountId::new(key.public_key().clone());
        submit_and_observe(
            network,
            &admin,
            Transfer::asset_quantity(asset.clone(), allocation.clone(), owner.clone()).into(),
        )?;
        let client = network.peers()[0].client_for(&owner, key.private_key().clone());
        submit_and_observe(
            network,
            &client,
            RegisterCitizen {
                owner: owner.clone(),
                amount: bond.clone(),
            }
            .into(),
        )?;
        citizens.insert(owner, client);
    }
    Ok(citizens)
}

fn carry(network: &Network) -> Result<()> {
    let client = network.client();
    harness::carry_to_height(
        network,
        &client,
        harness::tip(&client)? + 1,
        "anonymous Parliament lifecycle",
    )
}

fn read(peer: &NetworkPeer, id: GovernanceAttemptId) -> Result<AnonymousParliamentAttemptStateV1> {
    let client = peer.client();
    let bytes = client.client().anonymous_parliament_attempt(&id)?;
    let attempt: AnonymousParliamentAttemptStateV1 = norito::decode_canonical(&bytes)?;
    attempt.validate(client.client().network_id())?;
    ensure!(attempt.attempt().id == id, "peer returned another attempt");
    Ok(attempt)
}

fn transition(
    network: &Network,
    c: &Client,
    id: GovernanceAttemptId,
    transition: AnonymousParliamentTransitionV1,
) -> Result<()> {
    let instruction = c.client().post_anonymous_parliament_transition_draft(
        &SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id: id,
            transition,
        },
    )?;
    submit_and_observe(network, c, instruction)
}

/// A timeout, unrelated validation error or HTTP failure is never a credential verdict.
fn check_registration_refusal(result: Result<u64>, expected: &str) -> Result<u64> {
    use iroha_data_model::isi::error::InstructionExecutionError;
    let error = result
        .err()
        .ok_or_else(|| eyre!("invalid registration was applied"))?;
    // The blocking SDK combines the global status with the signer's authenticated
    // details read. A matching local admission refusal alone cannot prove rollback.
    let height = error
        .downcast_ref::<TransactionFinalityFailure>()
        .map(TransactionFinalityFailure::response)
        .filter(|response| {
            response.scope == "global"
                && response.resolved_from == "state"
                && response.status.kind == "Rejected"
        })
        .and_then(|response| response.status.block_height)
        .filter(|height| *height > 0)
        .ok_or_else(|| eyre!("missing committed registration rejection height"))?;
    let Some(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
        InstructionExecutionError::InvariantViolation(message),
    ))) = error.downcast_ref::<TransactionRejectionReason>()
    else {
        return Err(eyre!("missing typed Parliament registration rejection"));
    };
    ensure!(
        message.as_ref() == format!("anonymous Parliament step refused: {expected}"),
        "registration failed for a different reason"
    );
    Ok(height)
}

fn public_example(
    dir: &Path,
    name: &str,
    args: &[&std::ffi::OsStr],
    input: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut child = Command::new(dir.join(name))
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        // The outer evidence stream must not contain wallet interaction or child diagnostics.
        .stderr(Stdio::null())
        .spawn()
        .wrap_err_with(|| {
            format!(
                "start the candidate's {name} example from {}",
                dir.display()
            )
        })?;
    if let Some(bytes) = input {
        child
            .stdin
            .take()
            .ok_or_else(|| eyre!("missing wallet input"))?
            .write_all(bytes)?;
    }
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "{name} exited {}", output.status);
    Ok(output.stdout)
}

fn store(dir: &PrivateDirectory, name: &str, bytes: &[u8]) -> Result<()> {
    dir.write_atomic(name, bytes, PublishMode::CreateNew)?;
    dir.sync()?;
    Ok(())
}

fn vote_config(
    dir: &PrivateDirectory,
    network: &Network,
    peer: &NetworkPeer,
    name: &str,
) -> Result<()> {
    // The stock client requires a key in its local configuration. This throwaway key has
    // no registered account, money or permission and neither public ballot route sends it.
    let ephemeral = KeyPair::random();
    let config = format!(
        "chain = {:?}\nnetwork_id = {:?}\ntorii_url = {:?}\n[account]\nchain_discriminant = 753\npublic_key = {:?}\nprivate_key = {:?}\n",
        network.chain_id().to_string(),
        network.network_id().to_string(),
        peer.torii_url(),
        ephemeral.public_key().to_string(),
        ExposedPrivateKey(ephemeral.private_key().clone()).to_string()
    );
    store(dir, name, config.as_bytes())
}

struct PolicySeat {
    assignment: ParliamentSeatAssignmentV1,
    commitment: CredentialCommitmentV1,
    wallet: PathBuf,
}

fn invitations(
    network: &Network,
    id: GovernanceAttemptId,
    citizens: &BTreeMap<AccountId, Client>,
    root: &Path,
    examples: &Path,
) -> Result<(Vec<PolicySeat>, BallotBodyContextV1)> {
    let peer = &network.peers()[0];
    let state = read(peer, id)?;
    let generation = state
        .generations()
        .first()
        .ok_or_else(|| eyre!("initial sortition is missing"))?;
    ensure!(
        generation.candidates().iter().eq(citizens.keys())
            && generation.elections().len() == 7
            && matches!(generation.status(), AnonymousGenerationStatusV1::Drawn(draw)
                if draw.assignment_cap == Some(1) && draw.at.height == generation.slot()),
        "the first native draw did not allocate the seven bodies from exactly the funded citizens"
    );
    eprintln!("BALLOT_STAGE stage=sortition bodies=7 citizens={CITIZENS}");
    let mut seats = Vec::new();
    let mut voter = None;
    let mut first_registration = None;
    for election in generation.elections() {
        ensure!(
            election.primaries().len() == 3,
            "the real native pulse did not draw three primaries for {:?}",
            election.body()
        );
        for seat in election.primaries() {
            let signer = citizens
                .get(&seat.member)
                .ok_or_else(|| eyre!("missing the invited citizen signer"))?;
            if BodyDecisionModeV1::of(election.body()) == BodyDecisionModeV1::AnonymousBallot {
                let body = state.binding_body_context(&network.network_id(), election.id())?;
                let assignment = hex::encode(seat.assignment_id.as_bytes());
                let wallet = root.join(&assignment);
                let directory = PrivateDirectory::open_or_create(&wallet)?;
                store(&directory, "body.nrt", &norito::encode_canonical(&body)?)?;
                let public = public_example(
                    examples,
                    "parliament_credential_draft",
                    &[
                        network.network_id().to_string().as_ref(),
                        seat.member.to_i105_for_discriminant(0x02f1)?.as_ref(),
                        wallet.join("body.nrt").as_os_str(),
                        assignment.as_ref(),
                        wallet.as_os_str(),
                    ],
                    None,
                )?;
                let registration: RegisterParliamentCredentialV1 =
                    norito::json::from_slice(&public)?;
                ensure!(
                    registration.governance_attempt_id == id
                        && registration.election_attempt_id == election.id(),
                    "registration draft differs from the invitation"
                );
                let instruction = signer
                    .client()
                    .post_parliament_credential_draft(&registration)?;
                let commitment = registration.registration.commitment;
                if election.body() == POLICY && seats.len() < 2 {
                    let before = read(peer, id)?;
                    let rejected_at = if let Some(first) = first_registration.as_ref() {
                        // A different invited signer cannot reuse the first commitment.
                        check_registration_refusal(
                            harness::submit_applied(
                                signer,
                                signer.client().post_parliament_credential_draft(first)?,
                            ),
                            "the commitment is already registered for a seat of this election attempt",
                        )?
                    } else {
                        let mut forged = registration.clone();
                        let mut auth = forged.registration.authorization.into_bytes();
                        auth[0] ^= 1;
                        forged.registration.authorization = RegistrationAuthorizationV1::new(auth);
                        first_registration = Some(registration);
                        check_registration_refusal(
                            harness::submit_applied(
                                signer,
                                signer.client().post_parliament_credential_draft(&forged)?,
                            ),
                            "the registration proof is rejected",
                        )?
                    };
                    harness::await_height_on_every_peer(network, rejected_at)?;
                    for validator in network.validators() {
                        ensure!(
                            read(validator, id)? == before,
                            "rejected proof changed the attempt"
                        );
                    }
                }
                submit_and_observe(network, signer, instruction)?;
                if election.body() == POLICY {
                    voter = Some(body);
                    seats.push(PolicySeat {
                        assignment: seat.clone(),
                        commitment,
                        wallet,
                    });
                }
            } else {
                transition(
                    network,
                    signer,
                    id,
                    AnonymousParliamentTransitionV1::RecordInvitationResponse(
                        ParliamentRecordInvitationResponseV1 {
                            election_attempt_id: election.id(),
                            body: election.body(),
                            decision: ParliamentInvitationDecisionV1::Accept,
                        },
                    ),
                )?;
            }
        }
    }
    ensure!(seats.len() == 3, "unexpected Policy Jury size");
    Ok((
        seats,
        voter.ok_or_else(|| eyre!("no Policy Jury credential"))?,
    ))
}

fn unix_ms() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

fn wait_until(ms: u64) -> Result<()> {
    std::thread::sleep(Duration::from_millis(ms.saturating_sub(unix_ms()?)));
    Ok(())
}

fn govern_to_opening(
    network: &Network,
    id: GovernanceAttemptId,
    citizens: &BTreeMap<AccountId, Client>,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1_800);
    loop {
        ensure!(
            Instant::now() < deadline,
            "the public bodies did not reach the jury opening"
        );
        let state = read(&network.peers()[0], id)?;
        ensure!(
            !state.is_terminal(),
            "the attempt ended before jury opening"
        );
        if state.opening_at_ms(POLICY).is_some() {
            ensure!(
                state
                    .policy()
                    .required_bodies
                    .iter()
                    .filter(|required| required.decision_mode == BodyDecisionModeV1::PublicFinding)
                    .filter(|required| state.result(required.body).is_some())
                    .count()
                    == 6,
                "the jury opened without all six public findings"
            );
            carry(network)?;
            carry(network)?;
            return Ok(());
        }
        let mut submitted = false;
        for required in &state.policy().required_bodies {
            let Some(body) = state.body(required.body) else {
                continue;
            };
            if required.decision_mode == BodyDecisionModeV1::AnonymousBallot
                || !body
                    .current_phase()
                    .is_some_and(|p| p.phase == DeliberationPhaseV1::Reflection)
                || !body.finding().is_some_and(|f| f.decision().is_none())
            {
                continue;
            }
            let instance = body.sealed_body().body_instance_id;
            let result_root: [u8; 32] = iroha_crypto::Hash::new(norito::encode_canonical(&(
                id,
                instance,
                "four-peer public finding",
            ))?)
            .into();
            let quorum = iroha_data_model::governance::types::parliament_quorum_seats_v1(
                u32::from(body.sealed_body().seats),
            );
            for seat in body.seats().iter().take(usize::try_from(quorum)?) {
                if body
                    .finding()
                    .is_some_and(|f| f.endorsements().contains_key(&seat.assignment_id))
                {
                    continue;
                }
                transition(
                    network,
                    &citizens[&seat.member],
                    id,
                    AnonymousParliamentTransitionV1::EndorsePublicFinding(
                        ParliamentEndorsePublicFindingV1 {
                            body_instance_id: instance,
                            result_root,
                        },
                    ),
                )?;
                submitted = true;
            }
        }
        if !submitted && let Some(due) = state.lifecycle_items()?.iter().map(|i| i.due_ms).min() {
            wait_until(due.min(unix_ms()?.saturating_add(30_000)))?;
        }
        carry(network)?;
    }
}

struct Opened {
    anchor: GovernanceAnchorV1,
    scope: BallotScopeV1,
    board: ParliamentBallotBoardRecordV1,
}

/// Rebuild both projections from the actual seats that registered above. A peer
/// returning the right set of commitments under substituted assignments must fail.
fn check_membership(board: &ParliamentBallotBoardRecordV1, seats: &[PolicySeat]) -> Result<()> {
    let list = board.context.sealed_list()?;
    let pairs: Vec<_> = seats
        .iter()
        .map(|seat| SealedRegistrationPairV1 {
            assignment_id: seat.assignment.assignment_id,
            commitment: seat.commitment,
        })
        .collect();
    let mapping =
        digests::registration_mapping_digest_v1(&list, &board.context.list_digest, &pairs)?;
    let mut assignments: Vec<_> = seats.iter().map(|seat| seat.assignment.clone()).collect();
    assignments.sort_unstable_by(|a, b| a.assignment_id.as_bytes().cmp(b.assignment_id.as_bytes()));
    let election_attempt_id = board.context.body_context.election_attempt_id;
    let roster = digests::anonymous_roster_root_v1(&AnonymousParliamentRosterRootPreimageV1 {
        election_attempt_id,
        assignments,
        anonymous_ballot: Some(AnonymousRosterBindingV1 {
            list_digest: board.context.list_digest,
            seats: list.seats,
            profile_id: list.profile_id,
        }),
    })?;
    ensure!(
        mapping == board.registration_mapping_digest
            && roster == board.roster_root
            && checked_anonymous_body_instance_id_v1(election_attempt_id, &roster)?
                == board.body_instance_id,
        "certified seal differs from registered seats"
    );
    Ok(())
}

fn authenticated_opening(
    network: &Network,
    voter: BallotBodyContextV1,
    proposal: &ProposalKind,
    purpose: ParliamentBallotPurposeV1,
) -> Result<Opened> {
    let client = network.peers()[0].client();
    let proof = |h| {
        client
            .client()
            .get_sumeragi_finality_proof(NonZeroU64::new(h).unwrap(), SumeragiRootScope::Global)
    };
    let origin = network.genesis().0;
    let first = proof(1)?;
    let mut verifier = SumeragiFinalityVerifier::new(
        &origin,
        network.chain_id().as_ref(),
        first.committee.clone(),
    )?;
    verifier.verify(&first)?;
    let mut sealed = None;
    let mut opened: Option<(GovernanceAnchorV1, CastingOpenedV1)> = None;
    let mut clock = None;
    for h in 2..=harness::tip(&client)? {
        let block = verifier.verify(&proof(h)?)?;
        verifier.retain_recent_decisions(3);
        let time = u64::try_from(block.header().creation_time().as_millis())?;
        for output in block.block().execution_outputs() {
            let ExecutionOutputV1::GovernanceBlockStart(row) = output else {
                break;
            };
            row.validate()?;
            ensure!(
                row.anchor.height() == h && row.anchor.timestamp_ms() == time,
                "governance anchor differs from its certified block"
            );
            let GovernanceOutputAnchorV1::Pass(anchor) = row.anchor else {
                if let GovernanceBlockStartEventV1::CastingClockEstablished(event) = &row.event
                    && opened.is_some_and(|(_, opening)| opening.scope == event.scope)
                {
                    let at = BallotCastingClockV1 {
                        height: h,
                        timestamp_ms: time,
                    };
                    ensure!(
                        clock.replace((at, *event)).is_none(),
                        "repeated casting clock"
                    );
                }
                continue;
            };
            match &row.event {
                GovernanceBlockStartEventV1::SealedCredentialListPublished(event)
                    if event.body_context == voter =>
                {
                    ensure!(
                        sealed.replace((anchor, event.clone())).is_none(),
                        "repeated credential seal"
                    );
                }
                GovernanceBlockStartEventV1::CastingOpened(event)
                    if event.body_context == voter =>
                {
                    ensure!(
                        opened.replace((anchor, *event)).is_none(),
                        "repeated casting opening"
                    );
                }
                _ => {}
            }
        }
    }
    let (anchor, seal) = sealed.ok_or_else(|| eyre!("missing certified credential publication"))?;
    let (opening, event) = opened.ok_or_else(|| eyre!("missing certified casting opening"))?;
    let bytes = client.client().anonymous_ballot_board(&event.scope)?;
    let board: ParliamentBallotBoardRecordV1 = norito::decode_canonical(&bytes)?;
    check_open_board(
        &board,
        voter,
        (proposal, purpose),
        (anchor, &seal),
        (opening, &event),
        clock.ok_or_else(|| eyre!("missing certified casting clock"))?,
    )?;
    Ok(Opened {
        anchor,
        scope: event.scope,
        board,
    })
}

#[allow(
    clippy::suspicious_operation_groupings,
    reason = "the board is sealed at the credential list's anchor; anchors have no sealed time"
)]
fn check_open_board(
    board: &ParliamentBallotBoardRecordV1,
    voter: BallotBodyContextV1,
    (proposal, purpose): (&ProposalKind, ParliamentBallotPurposeV1),
    (anchor, seal): (GovernanceAnchorV1, &SealedCredentialListPublishedV1),
    (opening, event): (GovernanceAnchorV1, &CastingOpenedV1),
    (at, clock): (BallotCastingClockV1, CastingClockEstablishedV1),
) -> Result<()> {
    board.validate()?;
    ensure!(
        anchor.height < opening.height
            && board.sealed_timestamp_ms == anchor.timestamp_ms
            && anchor.timestamp_ms <= event.opening_at_ms
            && event.opening_at_ms <= opening.timestamp_ms
            && opening.height.checked_add(1) == Some(at.height)
            && opening.timestamp_ms <= at.timestamp_ms
            && board.casting_clock == Some(at)
            && clock.scope == event.scope
            && clock.casting_window_ms == board.context.policy.binding.casting_window_ms
            && at.timestamp_ms.checked_add(clock.casting_window_ms) == Some(clock.closing_ms),
        "board chronology differs from certified execution"
    );
    ensure!(
        board.context.body_context == voter
            && seal.body_context == voter
            && event.body_context == voter
            && board.context.proposal_digest == digests::proposal_digest_v1(proposal)?
            && board.purpose == purpose
            && board.opening_at_ms == Some(event.opening_at_ms)
            && board.proposal_content_id
                == iroha_data_model::governance::types::ProposalContentId::derive_checked_v1(
                    proposal
                )?
            && board.body_instance_id == seal.body_instance_id
            && board.body_instance_id == event.body_instance_id
            && board.context.policy_hash == event.policy_hash
            && board.opening == Some(opening)
            && board.roster_root == seal.roster_root
            && board.context.list_digest == seal.list_digest
            && board.registration_mapping_digest == seal.registration_mapping_digest
            && SealedCredentialListBytesV1::from_list(&board.context.sealed_list()?)?
                == seal.sealed_list_bytes
            && board.entries.is_empty()
            && board.closure.is_none(),
        "board differs from the certified seal or opening"
    );
    Ok(())
}

fn closed_reads(
    network: &Network,
    opened: &Opened,
    id: GovernanceAttemptId,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut agreed = None;
    for peer in network.validators() {
        let client = peer.client();
        let board = client.client().anonymous_ballot_board(&opened.scope)?;
        let parsed: ParliamentBallotBoardRecordV1 = norito::decode_canonical(&board)?;
        let closed = parsed
            .closure
            .as_ref()
            .ok_or_else(|| eyre!("the jury did not close"))?;
        ensure!(
            (
                closed.accepted_ballots,
                closed.aye,
                closed.nay,
                closed.abstain
            ) == (2, 1, 1, 0)
                && closed.scope == opened.scope
                && closed.outcome == BallotOutcomeV1::NoQuorum
                && parsed.entries.len() == 2
                && parsed.entries[0].nullifier != parsed.entries[1].nullifier,
            "the closed corpus or two-voter outcome differs"
        );
        let state = read(peer, id)?;
        ensure!(
            matches!(state.rejection(), Some(AnonymousAttemptRejectionV1::Ballot(record)) if record.as_ref() == closed)
                && state.result(POLICY).is_none()
                && state.certificate().is_none(),
            "the jury result is missing or incorrectly certified"
        );
        let pair = (board, norito::encode_canonical(&state)?);
        ensure!(
            agreed.as_ref().is_none_or(|first| first == &pair),
            "validators disagree on the closed state"
        );
        agreed = Some(pair);
    }
    agreed.ok_or_else(|| eyre!("missing validators"))
}

// This fixture acknowledges three submissions. Only a certified Network result can
// describe the third as an executed rejection. A 202 alone proves no such thing.
fn committed_duplicates(report: &norito::json::Value) -> Result<u64> {
    let duplicates = report["rejected_duplicate"]
        .as_u64()
        .ok_or_else(|| eyre!("missing committed duplicate count"))?;
    ensure!(
        duplicates <= 1
            && report["ballots_verified"].as_u64() == Some(2 + duplicates)
            && report["accepted"].as_u64() == Some(2)
            && report["other_scope_ballots"].as_u64() == Some(0)
            && report["rejected_outside_window"].as_u64() == Some(0),
        "certified ballot decisions do not account for exactly the two casts and their retry"
    );
    Ok(duplicates)
}

#[test]
fn handled_retry_needs_a_certified_input_to_count_as_a_rejection() -> Result<()> {
    let report = |verified: u64, duplicates: u64, outside: u64| {
        norito::json!({
            "ballots_verified": verified,
            "accepted": 2,
            "other_scope_ballots": 0,
            "rejected_duplicate": duplicates,
            "rejected_outside_window": outside,
        })
    };
    assert_eq!(committed_duplicates(&report(2, 0, 0))?, 0);
    assert_eq!(committed_duplicates(&report(3, 1, 0))?, 1);
    for bad in [
        report(2, 1, 0),
        report(3, 0, 0),
        report(3, 0, 1),
        report(4, 2, 0),
        norito::json!({ "accepted": 2 }),
    ] {
        assert!(committed_duplicates(&bad).is_err());
    }
    Ok(())
}

/// Exercise the activated family with a separate runtime proposal bound to the same daemon. Every
/// board must carry `purpose`.
pub(super) fn exercise(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    daemon_digest: [u8; 32],
    purpose: ParliamentBallotPurposeV1,
) -> Result<()> {
    ensure!(
        network.validators().len() == 4
            && network.peers().iter().all(|p| p
                .api_address()
                .to_string()
                .parse::<std::net::SocketAddr>()
                .is_ok_and(|a| a.ip().is_loopback())),
        "this exercise requires four disposable localhost validators"
    );
    let examples = if let Some(path) = std::env::var_os("IROHA_PARLIAMENT_EXAMPLE_DIR") {
        PathBuf::from(path)
    } else {
        std::env::current_exe()?
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| eyre!("missing Cargo profile path"))?
            .join("examples")
    };
    let mut wallets = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        wallets.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let private = wallets.prefix("wallets-").tempdir_in(network.env_dir())?;
    let root = private.path();
    // Never retain a wallet or its configuration as replay evidence. A caller can
    // provide a fresh, private output directory separate from disposable custody.
    let archive = if let Some(path) = std::env::var_os("IROHA_PARLIAMENT_PUBLIC_REPLAY_DIR") {
        let archive = PrivateDirectory::open(&path)?;
        ensure!(
            archive.path().canonicalize()? == Path::new(&path)
                && !archive.path().starts_with(iroha_test_network::repo_root())
                && !archive.path().starts_with(network.env_dir())
                && archive.entries(1)?.is_empty(),
            "public replay requires a fresh private directory outside the checkout and network"
        );
        archive
    } else {
        PrivateDirectory::open(root)?.create_child("public-finality")?
    };
    let clients = fund_citizens(network)?;
    eprintln!("BALLOT_STAGE stage=citizens count={CITIZENS}");
    let admin = network.client();
    let draft = harness::draft_on_every_validator(
        network,
        "iroha.runtime.ivm_c10.v1",
        harness::tip(&admin)? + 100_000,
        daemon_digest,
    )?;
    // Runtime admission freezes the notice and timestamp in the source-bound creator.
    // A generic creator cannot supply runtime proposal metadata.
    let creator = CreateAnonymousRuntimeUpgradeAttemptV1 {
        request: AnonymousRuntimeUpgradeRequestV1::Initial {
            action: RuntimeUpgradeActionV1::Schedule(draft.change_set.clone()),
            provenance: Vec::new(),
        },
    };
    let height = harness::submit_applied(&admin, creator.into())?;
    harness::await_height_on_every_peer(network, height)?;
    let proposal = harness::runtime_upgrade_proposal(
        admin.client().account(),
        &draft.change_set,
        harness::NOTICE,
        harness::block_time_ms(network, &admin, height)?,
    );
    let id = checked_anonymous_governance_attempt_id_v1(
        iroha_data_model::governance::types::ProposalContentId::derive_checked_v1(&proposal)?,
        0,
    )?;
    for peer in network.validators() {
        ensure!(
            read(peer, id)?.proposal() == &proposal,
            "stored proposal differs from the admitted change"
        );
    }
    eprintln!("BALLOT_STAGE stage=proposal_stored validators=4");
    for _ in 0..3 {
        carry(network)?;
    }
    ensure!(
        read(&network.peers()[0], id)?
            .qualification()
            .ended()
            .is_some(),
        "qualification has not ended"
    );
    transition(
        network,
        &admin,
        id,
        AnonymousParliamentTransitionV1::RegisterInitialSortition,
    )?;
    let state = read(&network.peers()[0], id)?;
    // A keepalive may already have carried the chain through the draw.
    let slot = state
        .generations()
        .first()
        .ok_or_else(|| eyre!("missing sortition generation"))?
        .slot();
    harness::carry_to_height(network, &admin, slot, "native Parliament draw")?;
    let (mut seats, voter) = invitations(network, id, &clients, root, &examples)?;
    eprintln!("BALLOT_STAGE stage=registrations_checked accepted=3 refused=2");
    govern_to_opening(network, id, &clients)?;
    let opened = authenticated_opening(network, voter, &proposal, purpose)?;
    check_membership(&opened.board, &seats)?;
    // Keep the public cast order independent of the signed registration order.
    seats.shuffle(&mut rand::rng());
    ensure!(
        opened.board.context.policy.binding.stamp_difficulty_bits == 28
            && opened.board.context.policy.binding.casting_window_ms == CASTING_WINDOW_MS
            && opened.board.context.policy.binding.capacity_commitment
                == BallotCapacityCommitmentV1::from_parameters(
                    &ballot_parameters(),
                    BLOCK_CADENCE_MS
                ),
        "unexpected candidate stamp or casting window"
    );
    eprintln!(
        "BALLOT_STAGE stage=casting_opened findings=6 stamp_bits=28 window_ms={CASTING_WINDOW_MS}"
    );
    let restart = || -> Result<()> {
        let height = harness::tip(&admin)?;
        harness::await_height_on_every_peer(network, height)?;
        runtime.block_on(network.shutdown());
        // This entry point requires every original signed genesis on disk and waits for
        // current-run HTTP readiness on all peers. No validator gets any new settings.
        runtime.block_on(network.restart_with_first_validator_layer(&Default::default()))?;
        harness::await_height_on_every_peer(network, height)
    };
    let mut entries = Vec::new();
    // Two of three reaches ceil(2S/3), but turnout is below the absolute floor of three.
    // Retry after a full restart so an in-memory pending claim cannot mask a lost nullifier.
    for (peer, index, choice) in [(0, 0, "aye"), (1, 1, "nay"), (2, 0, "aye")] {
        let wallet = &seats[index].wallet;
        let directory = PrivateDirectory::open(wallet)?;
        if peer < 2 {
            store(
                &directory,
                "sealed-board.nrt",
                &norito::encode_canonical(&opened.board)?,
            )?;
        } else {
            restart()?;
            let mut restored = opened.board.clone();
            restored.entries.clone_from(&entries);
            let expected = norito::encode_canonical(&restored)?;
            for validator in network.validators() {
                let actual = validator
                    .client()
                    .client()
                    .anonymous_ballot_board(&opened.scope)?;
                if actual != expected {
                    let board: ParliamentBallotBoardRecordV1 = norito::decode_canonical(&actual)?;
                    ensure!(
                        board.closure.is_none(),
                        "casting window expired during retained-store restart"
                    );
                    return Err(eyre!("open board changed across retained-store restart"));
                }
            }
            eprintln!("BALLOT_STAGE stage=open_restart validators=4");
        }
        let name = format!("peer-{peer}.toml");
        vote_config(&directory, network, &network.peers()[peer], &name)?;
        let handled = public_example(
            &examples,
            "parliament_ballot_wallet",
            &[
                wallet.join(name).as_os_str(),
                wallet.as_os_str(),
                "--resume".as_ref(),
            ],
            Some(format!("{choice}\nsubmit\n").as_bytes()),
        )?;
        ensure!(
            handled == b"Peer returned 202. Confirm inclusion from the whole public board.\n",
            "wallet did not confirm peer handling"
        );
        let ready = directory.read("ready-ballot.nrt", ANONYMOUS_BALLOT_ENVELOPE_MAX_BYTES_V1)?;
        let digest = digests::envelope_digest_v1(&ready)?;
        let deadline = Instant::now() + Duration::from_secs(240);
        loop {
            carry(network)?;
            let bytes = admin.client().anonymous_ballot_board(&opened.scope)?;
            let board: ParliamentBallotBoardRecordV1 = norito::decode_canonical(&bytes)?;
            let expected = (peer + 1).min(2);
            ensure!(
                board.entries.starts_with(&entries) && board.entries.len() <= expected,
                "a duplicate or changed corpus entry was committed"
            );
            if board.entries.len() == expected {
                ensure!(
                    board.closure.is_none()
                        && board.entries[index].envelope_digest == digest
                        && board
                            .entries
                            .iter()
                            .zip([BallotChoiceV1::Aye, BallotChoiceV1::Nay])
                            .all(|(entry, vote)| entry.scope == opened.scope && entry.vote == vote),
                    "unexpected vote or closed board during casting"
                );
                entries = board.entries;
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "admitted ballot did not reach the public corpus"
            );
        }
    }
    eprintln!("BALLOT_STAGE stage=casts_checked accepted=2 submissions=3");
    let wallet = &seats[0].wallet;
    let pre = PrivateDirectory::open(wallet)?;
    let config = wallet.join("peer-0.toml");
    let closing = opened
        .board
        .casting_clock
        .as_ref()
        .unwrap()
        .timestamp_ms
        .checked_add(CASTING_WINDOW_MS)
        .ok_or_else(|| eyre!("closing time overflow"))?;
    wait_until(closing)?;
    carry(network)?;
    let before = closed_reads(network, &opened, id)?;
    let closed: ParliamentBallotBoardRecordV1 = norito::decode_canonical(&before.0)?;
    let mut expected = opened.board.clone();
    expected.entries = entries;
    expected.closure = closed.closure;
    ensure!(
        expected == closed,
        "closure changed the frozen board or accepted votes"
    );
    eprintln!("BALLOT_STAGE stage=closed validators=4 accepted=2 quorum=false");
    store(&archive, "closed.nrt", &before.0)?;
    store(
        &archive,
        "sealed-board.nrt",
        &norito::encode_canonical(&opened.board)?,
    )?;
    let proofs = archive.create_child("proofs")?;
    eprintln!(
        "BALLOT_REPLAY_PINS chain={} network={} height={} position={}",
        network.chain_id(),
        network.network_id(),
        opened.anchor.height,
        opened.anchor.position,
    );
    let verify = |source: &[&std::ffi::OsStr]| -> Result<Vec<u8>> {
        let path = archive.path().join("closed.nrt");
        let height = opened.anchor.height.to_string();
        let position = opened.anchor.position.to_string();
        let mut args = vec![std::ffi::OsStr::new("--json")];
        args.extend_from_slice(source);
        args.extend([path.as_os_str(), height.as_ref(), position.as_ref()]);
        public_example(&examples, "parliament_ballot_verify", &args, None)
    };
    let online = verify(&[
        "--save-finality".as_ref(),
        proofs.path().as_os_str(),
        config.as_os_str(),
    ])?;
    ensure!(
        !online.is_empty()
            && verify(&[
                "--offline".as_ref(),
                network.chain_id().to_string().as_ref(),
                network.network_id().to_string().as_ref(),
                proofs.path().as_os_str(),
            ])? == online,
        "offline finality replay differs from the live verdict"
    );
    let receipt: norito::json::Value = norito::json::from_slice(&online)?;
    let duplicates = committed_duplicates(&receipt)?;
    let record = closed
        .closure
        .as_ref()
        .ok_or_else(|| eyre!("missing closure"))?;
    let blocks = record
        .closure_anchor
        .height
        .checked_sub(record.opening_anchor.height)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| eyre!("invalid casting interval"))?;
    ensure!(
        receipt["chain"].as_str() == Some(network.chain_id().as_str())
            && receipt["network_id"].as_str() == Some(network.network_id().to_string().as_str())
            && receipt["seal"] == norito::json::to_value(&opened.anchor)?
            && receipt["closure"] == norito::json::to_value(record)?
            && receipt["result_root"].as_str()
                == Some(hex::encode(record.result_root()?.as_bytes()).as_str())
            && receipt["blocks"].as_u64() == Some(blocks),
        "independent replay differs from the pinned network, seal, interval or result"
    );
    eprintln!("BALLOT_STAGE stage=replayed blocks={blocks} committed_duplicates={duplicates}");
    restart()?;
    ensure!(
        closed_reads(network, &opened, id)? == before,
        "closed board or attempt changed on retained-store restart"
    );
    eprintln!("BALLOT_STAGE stage=closed_restart validators=4");
    vote_config(&pre, network, &network.peers()[3], "restored.toml")?;
    ensure!(
        verify(&[wallet.join("restored.toml").as_os_str()])? == online,
        "restored peer replay differs from the original verdict"
    );
    store(&archive, "verified.json", &online)?;
    eprintln!("BALLOT_STAGE stage=replayed_after_restart");
    eprintln!(
        "ANONYMOUS_PARLIAMENT_BALLOT validators=4 accepted=2 aye=1 nay=1 quorum=false closed=true restarted=4"
    );
    Ok(())
}

#[test]
fn registration_rejections_require_the_exact_committed_verdict() {
    use iroha_data_model::isi::error::InstructionExecutionError;
    use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};
    let rejection = || {
        eyre::Report::new(TransactionRejectionReason::Validation(
            ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                "anonymous Parliament step refused: the registration proof is rejected".into(),
            )),
        ))
    };
    let rejected_at = |height| {
        let hash = iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
            b"refused credential",
        ));
        let response = PipelineTransactionStatusResponse::new(
            hash.to_string(),
            PipelineTransactionStatus {
                kind: "Rejected".into(),
                block_height: height,
            },
            "global".into(),
            "state".into(),
        );
        let failure = TransactionFinalityFailure::from_response(hash, response)
            .unwrap()
            .unwrap();
        Err(rejection().wrap_err(failure))
    };
    let reason = "the registration proof is rejected";
    assert_eq!(
        check_registration_refusal(rejected_at(Some(42)), reason).unwrap(),
        42
    );
    assert!(
        check_registration_refusal(rejected_at(Some(42)), "the assignment already responded")
            .is_err()
    );
    assert!(check_registration_refusal(Err(rejection()), reason).is_err());
    assert!(check_registration_refusal(rejected_at(None), reason).is_err());
    assert!(check_registration_refusal(Err(eyre!("timeout")), reason).is_err());
    assert!(check_registration_refusal(Ok(42), reason).is_err());
}

#[test]
fn the_opening_binds_the_registered_assignments_and_successor_clock() -> Result<()> {
    use iroha_data_model::governance::types::AssignmentId;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures/governance/anonymous_ballot_http_v1");
    let mut board: ParliamentBallotBoardRecordV1 =
        norito::decode_canonical(&std::fs::read(fixtures.join("board.nrt"))?)?;
    let state: AnonymousParliamentAttemptStateV1 =
        norito::decode_canonical(&std::fs::read(fixtures.join("attempt.nrt"))?)?;
    let registrations: Vec<(AssignmentId, ParliamentCredentialRecordV1)> =
        norito::decode_canonical(&std::fs::read(fixtures.join("registrations.nrt"))?)?;
    let voter = board.context.body_context;
    let jury = state.body(voter.body_role).unwrap();
    let mut seats: Vec<_> = jury
        .seats()
        .iter()
        .map(|seat| {
            let (_, record) = registrations
                .iter()
                .find(|(id, _)| *id == seat.assignment_id)
                .unwrap();
            PolicySeat {
                assignment: seat.clone(),
                commitment: record.commitment,
                wallet: PathBuf::new(),
            }
        })
        .collect();
    check_membership(&board, &seats)?;
    seats.reverse();
    check_membership(&board, &seats)?;
    // The list of commitments is unchanged, but two citizens have been interchanged.
    let (first, rest) = seats.split_first_mut().unwrap();
    std::mem::swap(&mut first.commitment, &mut rest[0].commitment);
    assert!(check_membership(&board, &seats).is_err());
    let (first, rest) = seats.split_first_mut().unwrap();
    std::mem::swap(&mut first.commitment, &mut rest[0].commitment);
    // Restoring the mapping but changing the members changes the roster root.
    std::mem::swap(&mut first.assignment.member, &mut rest[0].assignment.member);
    assert!(check_membership(&board, &seats).is_err());

    let seal = SealedCredentialListPublishedV1 {
        body_context: voter,
        body_instance_id: board.body_instance_id,
        roster_root: board.roster_root,
        list_digest: board.context.list_digest,
        registration_mapping_digest: board.registration_mapping_digest,
        sealed_list_bytes: SealedCredentialListBytesV1::from_list(&board.context.sealed_list()?)?,
    };
    let opening = board.opening.unwrap();
    let scope = CanonicalAnonymousBallotEnvelopeV1::from_canonical_bytes(std::fs::read(
        fixtures.join("ballot.nrt"),
    )?)?
    .envelope()?
    .ballot
    .scope;
    let opened = CastingOpenedV1 {
        body_context: voter,
        body_instance_id: board.body_instance_id,
        scope,
        policy_hash: board.context.policy_hash,
        opening_at_ms: board.opening_at_ms.unwrap(),
    };
    let at = BallotCastingClockV1 {
        height: opening.height + 1,
        timestamp_ms: opening.timestamp_ms + 1,
    };
    let casting_window_ms = board.context.policy.binding.casting_window_ms;
    let mut clock = CastingClockEstablishedV1 {
        scope,
        casting_window_ms,
        closing_ms: at.timestamp_ms + casting_window_ms,
    };
    let check = |board: &ParliamentBallotBoardRecordV1, at, clock| {
        check_open_board(
            board,
            voter,
            (
                state.proposal(),
                ParliamentBallotPurposeV1::CandidateTesting(
                    ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
                ),
            ),
            (jury.sealed_at(), &seal),
            (opening, &opened),
            (at, clock),
        )
    };
    assert!(check(&board, at, clock).is_err());
    board.casting_clock = Some(at);
    check(&board, at, clock)?;
    let late = BallotCastingClockV1 {
        height: at.height + 1,
        ..at
    };
    board.casting_clock = Some(late);
    assert!(check(&board, late, clock).is_err());
    let early = BallotCastingClockV1 {
        timestamp_ms: opening.timestamp_ms - 1,
        ..at
    };
    board.casting_clock = Some(early);
    assert!(
        check(
            &board,
            early,
            CastingClockEstablishedV1 {
                closing_ms: early.timestamp_ms + casting_window_ms,
                ..clock
            }
        )
        .is_err()
    );
    board.casting_clock = Some(at);
    clock.closing_ms += 1;
    assert!(check(&board, at, clock).is_err());
    Ok(())
}
