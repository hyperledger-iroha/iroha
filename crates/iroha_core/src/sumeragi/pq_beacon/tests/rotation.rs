//! Replace an entire ML-DSA committee using paid, consented candidate bonds.
//! No roster, readiness record, activation result or stake is seeded into State.
use crate::{
    state::{StateReadOnly, World, WorldReadOnly},
    sumeragi::{
        epoch_beacon::producer::NativeBeaconProducer,
        finality::pq::archive::{beacon_name, publish_beacon},
        pq_beacon::{
            live::{drive_applied_round, tests::Committee},
            test_support::{control, receipt, replicas},
        },
        test_chain::{CertifiedTestChain, Signers, TestChainConfig, staking_fixture_policy},
    },
};
use iroha_crypto::{Algorithm, KeyPair, Signature, SignatureOf};
use iroha_data_model::{
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    isi::{
        InstructionBox, Log, Mint, PublicLaneCandidateAuthorization, Register,
        RegisterPublicLaneCandidate, RegisterPublicLaneValidator, SetParameter,
    },
    nexus::{
        AdmitPqSeatV1, PqSeatReadinessV1, PublicLaneMonetaryPlanV1,
        PublicLaneMonetaryPreconditionV1, PublicLaneMonetaryRegistrationV1,
        PublicLaneMonetaryScopeV1, ValidatorCommitteeOperationV1, ValidatorCommitteePreparationV1,
    },
    parameter::{
        Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    },
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochDecisionV1},
    sumeragi_finality::{
        pq_beacon::{MAX_FREEZE_BYTES, RoundV1, fixture},
        pq_beacon_parameter_v1,
    },
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder, TransactionEntrypoint,
    },
};
use iroha_fs::PrivateDirectory;
use iroha_model_base::{peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::{NumericSpec, Quantity};
use mv::storage::StorageReadOnly;
use std::{num::NonZeroU64, time::Duration};

#[path = "rotation/publication.rs"]
mod publication;
#[path = "rotation/refusals.rs"]
mod refusals;
#[path = "rotation/snapshot.rs"]
mod snapshot;

const EPOCH: u64 = 6;
const FIRST: u64 = EPOCH * 2 + 1;
const LAST: u64 = EPOCH * 3;
const BOND: u64 = 1_000;

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
}

fn account(signer: &KeyPair) -> AccountId {
    AccountId::new(signer.public_key().clone())
}

fn operator(index: usize) -> KeyPair {
    key(0x70 + u8::try_from(index).unwrap())
}

fn target() -> Vec<KeyPair> {
    let mut keys = (0x80..0x84).map(key).collect::<Vec<_>>();
    keys.sort_by_key(|k| PeerId::new(k.public_key().clone()));
    keys
}

fn currency() -> AssetDefinitionId {
    SumeragiNposParameters::default().xor_asset_definition_id
}

fn escrow() -> AssetId {
    AssetId::new(currency(), account(&key(0x63)))
}

/// Two independent replicas of one funded genesis, each over its own copy of `world`.
fn funded(world: fn() -> World) -> (CertifiedTestChain, CertifiedTestChain) {
    let mut config = TestChainConfig::new(world(), 1_000);
    config.genesis_key = key(0x51);
    config.validator_keys = Some(fixture::validators());
    config.consensus_mode = SumeragiConsensusMode::Npos;
    let npos = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(EPOCH).unwrap(),
        max_validators: 4,
        finality_margin_blocks: 1,
        evidence_horizon_blocks: EPOCH,
        activation_lag_blocks: 1,
        slashing_delay_blocks: EPOCH,
        ..Default::default()
    };
    let mut staking = staking_fixture_policy(currency());
    staking.stake_escrow_account_id = account(&key(0x63));
    staking.slash_sink_account_id = account(&key(0x64));
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = currency();
    fees.fee_sink_account_id = account(&key(0x65));
    fees.base_fee = Quantity::one();
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    config.genesis_parameters = vec![
        Parameter::Custom(staking.into_custom_parameter().unwrap()),
        Parameter::Custom(fees.into_custom_parameter().unwrap()),
        Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            npos.epoch_length_blocks,
        )),
        Parameter::Custom(npos.into_custom_parameter()),
        Parameter::Custom(pq_beacon_parameter_v1()),
    ];
    config.genesis_instructions.push(
        Register::asset_definition(AssetDefinition::new(
            currency(),
            "Network XOR",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    );
    for seed in [0x63, 0x64, 0x65] {
        config
            .genesis_instructions
            .push(Register::account(Account::new(account(&key(seed)))).into());
    }
    // Four unprivileged candidate controllers and a separate payer for ordinary work.
    for i in 0..5 {
        let id = account(&operator(i));
        config.genesis_instructions.extend([
            Register::account(Account::new(id.clone())).into(),
            Mint::asset_quantity(BOND + 100, AssetId::new(currency(), id)).into(),
        ]);
    }
    let crypto = CryptoAdmissionPolicyV1::new(vec![Algorithm::MlDsa]).unwrap();
    replicas(config, crypto, world())
}

fn paid(
    chain: &CertifiedTestChain,
    index: usize,
    instruction: InstructionBox,
) -> TransactionEntrypoint {
    let signer = operator(index);
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        account(&signer),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                currency(),
                Quantity::one(),
            )],
            None,
        ),
    );
    builder.set_creation_time(Duration::from_millis((chain.height() + 1) * 1_000));
    builder.set_ttl(Duration::from_secs(60));
    TransactionEntrypoint::External(
        builder
            .with_instructions([instruction])
            .sign(signer.private_key()),
    )
}

fn join(chain: &CertifiedTestChain, index: usize, validator: &KeyPair) -> TransactionEntrypoint {
    let owner = account(&operator(index));
    let registration = RegisterPublicLaneValidator {
        lane_id: LaneId::SINGLE,
        validator: owner.clone(),
        peer_id: PeerId::new(validator.public_key().clone()),
        stake_account: owner.clone(),
        initial_stake: Quantity::from(BOND),
        metadata: Default::default(),
        monetary_plan: PublicLaneMonetaryPlanV1 {
            network_scope: PublicLaneMonetaryScopeV1::Network(chain.network_id()),
            valid_until_height: EPOCH - 1,
            source_asset: AssetId::new(currency(), owner),
            destination_asset: escrow(),
            amount: Quantity::from(BOND),
            precondition: PublicLaneMonetaryPreconditionV1::Registration(
                PublicLaneMonetaryRegistrationV1 {
                    activation_height: FIRST,
                },
            ),
        },
    };
    let consent =
        PublicLaneCandidateAuthorization::new(chain.network_id(), registration.clone(), FIRST);
    let admission = RegisterPublicLaneCandidate {
        registration,
        activation_height: FIRST,
        proof_of_possession: iroha_crypto::consensus_pop_prove(validator.private_key()).unwrap(),
        peer_signature: SignatureOf::new(validator.private_key(), &consent),
    };
    paid(chain, index, admission.into())
}

fn readiness_command(
    preparation: &ValidatorCommitteePreparationV1,
    index: usize,
    validator: &KeyPair,
) -> ValidatorCommitteeOperationV1 {
    assert_eq!(
        preparation.committee[index].validator.public_key(),
        validator.public_key()
    );
    let seat = u32::try_from(index).unwrap();
    let message = preparation.pq_readiness_message(seat).unwrap();
    let readiness = PqSeatReadinessV1 {
        validator_index: seat,
        signature: Signature::try_new(validator.private_key(), &message)
            .unwrap()
            .payload()
            .to_vec(),
    };
    readiness.verify(preparation).unwrap();
    ValidatorCommitteeOperationV1::AdmitPqSeat(AdmitPqSeatV1 {
        target_epoch: preparation.target_epoch,
        transition_id: preparation.transition_id().unwrap(),
        readiness,
    })
}

fn ready(
    chain: &CertifiedTestChain,
    preparation: &ValidatorCommitteePreparationV1,
    index: usize,
    validator: &KeyPair,
) -> TransactionEntrypoint {
    let command = readiness_command(preparation, index, validator);
    paid(
        chain,
        index,
        SetParameter::new(Parameter::Custom(command.into_custom_parameter())).into(),
    )
}

fn transition(
    chain: &CertifiedTestChain,
) -> iroha_data_model::nexus::ValidatorCommitteeTransitionV1 {
    chain
        .state()
        .view()
        .world()
        .validator_committee_transitions()
        .get(&2)
        .unwrap()
        .clone()
}

fn assert_bonds(chain: &CertifiedTestChain, replacement: &[KeyPair]) {
    let view = chain.state().view();
    let world = view.world();
    assert_eq!(
        world.assets().get(&escrow()).unwrap().as_ref(),
        &Quantity::from(BOND * 4)
    );
    for (i, key) in replacement.iter().enumerate() {
        let owner = account(&operator(i));
        let bond = world
            .public_lane_validators()
            .get(&(LaneId::SINGLE, owner.clone()))
            .unwrap();
        assert_eq!(bond.peer_id.public_key(), key.public_key());
        assert_eq!(bond.activation_height, FIRST);
        assert_eq!(bond.self_stake, Quantity::from(BOND));
        assert_eq!(bond.total_stake, bond.self_stake);
        if chain.height() == 2 {
            let liquid = AssetId::new(currency(), owner);
            assert_eq!(
                world.assets().get(&liquid).unwrap().as_ref(),
                &Quantity::from(99u64)
            );
        }
    }
}

fn run_epoch_step(
    chain: &mut CertifiedTestChain,
    producer: &mut NativeBeaconProducer,
    inbox: &PrivateDirectory,
    replacement: &[KeyPair],
) {
    let height = chain.height() + 1;
    let freezing = if height % EPOCH == EPOCH - 2 {
        let round = {
            let view = chain.state().view();
            let current = &view
                .world()
                .consensus_schedule()
                .ready(height)
                .unwrap()
                .epoch;
            RoundV1::new(chain.instance().0, current).unwrap()
        };
        let committee = if height < FIRST {
            Committee::prepare(round, &fixture::validators())
        } else {
            Committee::prepare(round, replacement)
        };
        publish_beacon(inbox, height, committee.proposal.evidence()).unwrap();
        Some(committee)
    } else {
        None
    };
    let entries = match height {
        2 => replacement
            .iter()
            .enumerate()
            .map(|(i, key)| join(chain, i, key))
            .collect(),
        7 => {
            let selected = transition(chain).preparation;
            replacement
                .iter()
                .enumerate()
                .map(|(i, key)| ready(chain, &selected, i, key))
                .collect()
        }
        h if h == LAST + 1 => {
            use iroha_data_model::isi::staking::{
                PublicLanePeerBindingAuthorization, RebindPublicLaneValidatorPeer,
            };
            let signer = &replacement[0];
            let owner = account(&operator(0));
            let peer = PeerId::new(signer.public_key().clone());
            let consent = PublicLanePeerBindingAuthorization::renew_readiness(
                chain.network_id(),
                owner.clone(),
                peer.clone(),
                FIRST,
                chain.committed(LAST).block_hash(),
            );
            let renew = RebindPublicLaneValidatorPeer::new(
                LaneId::SINGLE,
                owner,
                peer,
                SignatureOf::try_new(signer.private_key(), &consent).unwrap(),
            );
            vec![paid(chain, 0, renew.into())]
        }
        _ => vec![paid(
            chain,
            4,
            Log::new(
                iroha_logger::Level::INFO,
                format!("paid PQ rotation {height}"),
            )
            .into(),
        )],
    };
    let expected = entries.len();
    let witness = control(chain, producer).unwrap();
    assert_eq!(
        !witness.is_empty(),
        matches!(height, 4 | 5 | 10 | 11 | 16 | 17)
    );
    let proposal = chain.proposal_entrypoints(entries);
    let committed = chain.commit_proposal(proposal, Signers::Quorum, witness);
    assert!(committed.commitment().beacon.is_none());
    let block = committed.block();
    assert_eq!(block.external_transactions().count(), expected);
    for i in 0..expected {
        let result = &block
            .network_output_at(u32::try_from(i).unwrap())
            .unwrap()
            .1
            .result;
        assert!(
            result.is_ok(),
            "H{height} tx {i}: {:?}",
            block.output_error(i)
        );
        let fee = result.nexus_fee_receipt().expect("real fee debit");
        fee.validate_for_network_input(block.network_entrypoint_at(i).unwrap(), height)
            .unwrap();
        assert_eq!(fee.fee_amount, Quantity::one());
        assert_eq!(fee.fee_asset_id, currency());
    }
    if let Some(committee) = freezing {
        let verified = receipt(chain);
        let frame = committee.open(verified.block());
        publish_beacon(inbox, height + 1, &frame).unwrap();
    }
}

fn assert_activated(chain: &CertifiedTestChain, selected: &ValidatorCommitteePreparationV1) {
    let result = transition(chain);
    result.validate().unwrap();
    assert_eq!(&result.preparation, selected);
    assert!(result.credentials.is_none() && result.readiness.is_empty());
    assert_eq!(result.pq_readiness.len(), 4);
    let activated = result.outcome.unwrap();
    assert_eq!(activated.decision, ValidatorEpochDecisionV1::Activate);
    assert_eq!(activated.beacon, BeaconEpochBindingV1::PqV1);
    assert_eq!(activated.transition_id, selected.transition_id().unwrap());
    assert_eq!(activated.authority_generation, 1);
    assert_eq!(activated.first_height, FIRST);
    let last = chain.committed(FIRST - 1);
    let schedule = &last.commitment().schedule;
    assert_eq!(schedule.current.authorization.authority_generation, 0);
    assert_ne!(schedule.current.committee, selected.committee);
    let next = &schedule.boundary.as_ref().unwrap().next;
    assert_eq!(next.authorization, activated);
    assert_eq!(next.committee, selected.committee);
    assert_eq!(&chain.committed(FIRST).commitment().schedule.current, next);
}

/// A node restarting from a World snapshot at this tip accepts the retained progress.
fn assert_restorable(chain: &CertifiedTestChain) {
    let view = chain.state().view();
    let hashes = view.block_hashes().iter().copied().collect::<Vec<_>>();
    crate::state::validator_committee::validate_committed_progress(
        view.world(),
        view.chain_id(),
        *view.network_id(),
        &hashes,
        chain.kura(),
        &chain.state().ivm_execution_budget(),
    )
    .unwrap_or_else(|error| panic!("restore at height {}: {error:?}", chain.height()));
}

/// Native ML-DSA execution needs a large stack and an entered runtime.
fn run(body: fn()) {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async { body() });
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn funded_pq_candidates_activate_and_recover_their_native_generation() {
    run(rotate);
}

fn rotate() {
    let (mut chain, mut restart) = funded(World::new);
    let scratch = tempfile::tempdir().unwrap();
    let directory =
        |name: &str| PrivateDirectory::open_or_create(scratch.path().join(name)).unwrap();
    let inbox = directory("input");
    let archive = directory("committed");
    chain
        .state()
        .attach_pq_beacon_inbox(inbox.retain().unwrap(), archive.retain().unwrap())
        .unwrap();
    let replacement = target();
    for key in &replacement {
        assert!(
            !chain
                .validators()
                .iter()
                .any(|(peer, _)| peer.public_key() == key.public_key())
        );
        chain.provision_candidate_custody(key).unwrap();
    }
    let mut producer = NativeBeaconProducer::new(chain.instance(), None, None);
    for height in 2..=EPOCH {
        run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
        if height == 2 {
            assert_bonds(&chain, &replacement);
        }
        if height == EPOCH - 1 {
            // No B transaction or signing capability. A running observer
            // must make the certified opening available to its publisher.
            let name = beacon_name(height);
            let poll = |ready| {
                let (round, next) =
                    drive_applied_round(chain.state(), chain.instance().0, &|| ready).unwrap();
                assert_eq!((round.boundary(), next), (EPOCH, EPOCH));
                assert_eq!(chain.height(), height);
            };
            poll(false);
            assert!(
                archive
                    .read_optional(&name, MAX_FREEZE_BYTES)
                    .unwrap()
                    .is_none()
            );
            let original = inbox.read(&name, MAX_FREEZE_BYTES).unwrap();
            for _ in 0..2 {
                poll(true);
                assert_eq!(
                    archive.read(&name, MAX_FREEZE_BYTES).unwrap().as_slice(),
                    original.as_slice()
                );
            }
        }
    }
    let election = transition(&chain);
    assert!(election.outcome.is_none() && election.pq_readiness.is_empty());
    let selected = election.preparation;
    assert_eq!(selected.target_epoch, 2);
    assert_eq!(selected.first_height, FIRST);
    assert_eq!(selected.authority_generation, 1);
    assert_eq!(selected.committee.len(), 4);
    for height in EPOCH + 1..=FIRST {
        run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
        if height == EPOCH + 1 {
            let progress = transition(&chain);
            progress.validate().unwrap();
            assert_eq!(progress.pq_readiness.len(), 4);
            assert!(progress.outcome.is_none());
        }
    }
    assert_activated(&chain, &selected);
    assert_bonds(&chain, &replacement);
    // The activation replaced one ML-DSA beacon binding with another. A snapshot
    // taken now or at any later height of this epoch must remain restorable.
    assert_restorable(&chain);

    for _ in FIRST + 1..=LAST {
        run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
    }
    assert_eq!(
        chain
            .committed(LAST)
            .commitment()
            .schedule
            .current
            .committee,
        selected.committee
    );
    // Restart from the same signed genesis with the entire original suffix
    // already durable, only public sideframes and no new validator secrets.
    let recovered = directory("recovered");
    restart
        .state()
        .attach_pq_beacon_inbox(directory("empty"), recovered.retain().unwrap())
        .unwrap();
    for h in [4, 5, 10, 11, 16, 17] {
        let frame = archive.read(beacon_name(h), MAX_FREEZE_BYTES).unwrap();
        publish_beacon(&recovered, h, &frame).unwrap();
    }
    assert_restorable(&chain);
    for h in 2..=LAST {
        restart
            .kura()
            .store_block(chain.committed(h).block().clone())
            .unwrap();
    }
    assert_eq!(restart.height(), 1);
    restart.replay_durable_unobserved_suffix().unwrap();
    assert_activated(&restart, &selected);
    assert_bonds(&restart, &replacement);
    for h in 2..=LAST {
        let original = chain.committed(h);
        let replay = restart.committed(h);
        assert_eq!(original.block_hash(), replay.block_hash());
        assert_eq!(original.core_hash(), replay.core_hash());
        assert_eq!(original.result(), replay.result());
    }
    publication::observe_handoff(&chain, &restart, &recovered, &replacement);

    // H12 selected the same set for a new challenge. Nobody renewed it,
    // so H18 retains service but suspends selection on the live and cold paths.
    use iroha_data_model::nexus::PublicLaneValidatorStatus::{Active, AwaitingReadiness};
    let check = |chain: &CertifiedTestChain, renewed: bool| {
        let view = chain.state().view();
        let world = view.world();
        let attempt = world.validator_committee_transitions().get(&3).unwrap();
        assert!(attempt.pq_readiness.is_empty());
        assert_eq!(
            attempt.outcome.unwrap().decision,
            ValidatorEpochDecisionV1::RetainAndCancel
        );
        assert!(world.validator_committee_transitions().get(&4).is_none());
        for i in 0..4 {
            let record = world
                .public_lane_validators()
                .get(&(LaneId::SINGLE, account(&operator(i))))
                .unwrap();
            let status = if renewed && i == 0 {
                Active
            } else {
                AwaitingReadiness(3)
            };
            assert_eq!(record.status, status);
        }
    };
    check(&chain, false);
    check(&restart, false);
    // Only the fee-paying owner with that exact peer's fresh signature
    // over the cancellation block may restore eligibility for future draws.
    run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
    check(&chain, true);
    assert_bonds(&chain, &replacement);
}
