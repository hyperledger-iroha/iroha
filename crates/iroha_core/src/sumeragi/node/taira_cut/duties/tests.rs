//! Every start height around the end of an epoch, and the kinds of triggers.
//!
//! The rules read only the State, so these tests need no store. The tests of the preparation
//! show that the refusals come from there.

use super::{
    super::tests::{add_c10_trigger, add_named_trigger, add_trigger, each_block, once},
    *,
};
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
    sumeragi::schedule::{
        ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig,
        ScheduledSlot,
    },
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    events::{EventFilterBox, pipeline::PipelineEventFilterBox, time::Schedule},
    ivm_c10::PipelineEventFilterBoxC10V1,
    nexus::{
        ValidatorCommitteePreparationV1, ValidatorCommitteeTransitionV1, ValidatorElectionPolicyV1,
    },
    parameter::{
        CustomParameter, Parameter,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameters},
    },
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochDecisionV1,
    },
};
use iroha_primitives::json::Json;
use std::num::NonZeroU64;

const PULSE: &str = "must carry a beacon pulse";
const ELECTS: &str = "ends its epoch";
const BEGINS: &str = "begins a new epoch";
const NO_NEXT: &str = "names no allowed A in this epoch or in the next one";

/// A four-seat committee authenticated by a signed test genesis, in epochs of `length` blocks.
struct Network {
    certified: ScheduledConfig,
    length: u64,
}

impl Network {
    fn new(length: u64) -> Self {
        let genesis = crate::sumeragi::epoch::tests::genesis_fixture(
            SumeragiConsensusMode::Npos,
            length,
            false,
        );
        let epoch = crate::sumeragi::epoch::authenticated_genesis(&genesis)
            .unwrap()
            .into_parts()
            .0;
        let certified = ScheduledConfig {
            height: 1,
            epoch,
            params: ChainParamsRecord::from_parameters(&SumeragiParameters::default()),
        };
        Self { certified, length }
    }

    fn parameters(&self) -> SumeragiNposParameters {
        SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(self.length).unwrap(),
            evidence_horizon_blocks: 1,
            slashing_delay_blocks: 1,
            ..SumeragiNposParameters::default()
        }
    }

    /// Epoch `number`, which keeps the committee of the epoch that `previous` names.
    fn epoch(&self, number: u64, previous: [u8; 32]) -> ValidatorEpochContextV1 {
        let mut epoch = self.certified.epoch.clone();
        let range = &mut epoch.authorization;
        range.epoch = number;
        range.first_height = number * self.length + 1;
        range.last_height = (number + 1) * self.length;
        range.previous_authorization_id = previous;
        range.decision = ValidatorEpochDecisionV1::Retain;
        range.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
            session_id: [0x41; 32],
            transcript_hash: [0x42; 32],
        });
        epoch
    }

    /// The World at `archived` with the three slots that a State holds there.
    fn world(&self, archived: u64) -> World {
        let current = self.epoch((archived - 1) / self.length, [0x40; 32]);
        let last = current.authorization.last_height;
        let successor = self.epoch(
            current.authorization.epoch + 1,
            current.authorization.authorization_id().unwrap(),
        );
        let params = self.certified.params;
        let slots = (archived..=archived + 2)
            .map(|height| {
                if height > last && archived < last {
                    return ScheduledSlot::PendingBoundary {
                        height,
                        boundary_height: last,
                        predecessor_context_id: current.context_id().unwrap(),
                        params,
                    };
                }
                let epoch = if height > last { &successor } else { &current };
                ScheduledSlot::Ready(ScheduledConfig {
                    height,
                    epoch: epoch.clone(),
                    params,
                })
            })
            .collect();
        let window = ConsensusSchedule::from_owned_entries(slots).unwrap();
        let mut world = World::new();
        world
            .set_parameter_for_testing(Parameter::Custom(self.parameters().into_custom_parameter()))
            .unwrap();
        let mut schedule = world.consensus_schedule.block();
        *schedule.get_mut() =
            RetainedConsensusSchedule::admit(&window, &AllocationBudget::new(16 << 20)).unwrap();
        schedule.commit();
        world
    }

    /// The reason against a start at `archived`, or `None` for an allowed height.
    fn refusal(&self, archived: u64) -> Option<String> {
        require_none(&self.world(archived).view(), archived).err()
    }

    /// Every height of `refused` names its block, the duty and `next`.
    fn refuses(&self, refused: [(u64, u64, &str); 4], next: &str) {
        for (archived, block, duty) in refused {
            let reason = self.refusal(archived).expect("a refused height");
            let start =
                format!("the Taira cut cannot start at A = {archived}: block {block} {duty}");
            assert!(reason.starts_with(&start), "{reason}");
            assert!(reason.ends_with(next), "{reason}");
        }
    }
}

#[test]
fn the_last_four_heights_of_every_epoch_are_refused_and_no_other() {
    let network = Network::new(3_600);
    // The present epoch of Taira ends at 25,200 and the next one at 28,800.
    for last in [25_200, 28_800] {
        assert_eq!(network.refusal(last - 4), None);
        network.refuses(
            [
                (last - 3, last - 1, PULSE),
                (last - 2, last - 1, PULSE),
                (last - 1, last, ELECTS),
                (last, last + 1, BEGINS),
            ],
            &format!("The next allowed A is {}", last + 1),
        );
        assert_eq!(network.refusal(last + 1), None);
    }
}

#[test]
fn the_rule_follows_the_epoch_length_of_the_state() {
    // Of five blocks only the first has two blocks without a duty after it.
    let network = Network::new(5);
    assert_eq!(network.refusal(11), None);
    network.refuses(
        [
            (12, 14, PULSE),
            (13, 14, PULSE),
            (14, 15, ELECTS),
            (15, 16, BEGINS),
        ],
        "The next allowed A is 16",
    );
    assert_eq!(network.refusal(16), None);
    // Of four blocks none has.
    Network::new(4).refuses(
        [
            (9, 11, PULSE),
            (10, 11, PULSE),
            (11, 12, ELECTS),
            (12, 13, BEGINS),
        ],
        NO_NEXT,
    );
}

#[test]
fn the_next_allowed_height_uses_the_frozen_end_of_the_next_epoch() {
    let network = Network::new(4);
    let mut world = network.world(10);
    let committee = network.certified.epoch.committee.clone();
    world.validator_committee_transitions.insert(
        3,
        ValidatorCommitteeTransitionV1 {
            preparation: ValidatorCommitteePreparationV1 {
                version: 1,
                network_id: network.certified.epoch.network_id,
                selection_epoch: 1,
                selection_height: 8,
                selection_anchor: HashOf::from_untyped_unchecked(Hash::new(b"selection")),
                target_epoch: 3,
                first_height: 13,
                last_height: 17,
                authority_generation: 1,
                preparing_authorization_id: [0x44; 32],
                election_seed: [0x45; 32],
                eligibility: ValidatorElectionPolicyV1::from_npos_parameters(&network.parameters())
                    .unwrap(),
                committee,
            },
            credentials: None,
            readiness: Vec::new(),
            pq_readiness: Vec::new(),
            outcome: None,
        },
    );
    let reason = require_none(&world.view(), 10).unwrap_err();
    assert!(reason.ends_with("The next allowed A is 13"), "{reason}");
}

#[test]
fn the_beacon_rule_of_the_epoch_decides_which_block_needs_a_pulse() {
    let network = Network::new(3_600);
    let world = World::new();
    let mut epoch = network.epoch(6, [0x40; 32]);
    let duty = |epoch: &ValidatorEpochContextV1, archived| {
        first_duty(&world.view(), epoch, archived)
            .unwrap()
            .map(|(block, _)| block)
    };
    assert_eq!(duty(&epoch, 25_196), None);
    // The post-quantum beacon has a second duty one block earlier.
    epoch.authorization.beacon = BeaconEpochBindingV1::PqV1;
    assert_eq!(duty(&epoch, 25_195), None);
    assert_eq!(duty(&epoch, 25_196), Some(25_198));
}

#[test]
fn a_state_without_a_committee_for_the_next_block_is_refused() {
    let reason = require_none(&World::new().view(), 3).unwrap_err();
    assert!(reason.contains("no committee for block 4"), "{reason}");
}

#[test]
fn a_registry_of_validation_fees_is_refused_by_name() {
    let mut world = World::new();
    require_no_fee_registry(&world.view(), 3).unwrap();
    let registry = CustomParameter::new(POLICY_REGISTRY_ID.clone(), Json::new(()));
    world
        .set_parameter_for_testing(Parameter::Custom(registry))
        .unwrap();
    let reason = require_no_fee_registry(&world.view(), 3).unwrap_err();
    let start = format!(
        "the Taira cut cannot start at A = 3: the State holds the parameter {}. ",
        POLICY_REGISTRY_ID.name()
    );
    assert!(reason.starts_with(&start), "{reason}");
}

/// The time of A in the trigger tests.
const TIME: Duration = Duration::from_millis(1_797_979_802_571);
const EARLIER: Duration = Duration::from_millis(1_797_979_802_570);

fn state(world: World) -> State {
    State::new(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn periodic() -> TimeEventFilter {
    let schedule = Schedule::starting_at(Duration::ZERO).with_period(Duration::from_millis(1_500));
    TimeEventFilter::new(ExecutionTime::Schedule(schedule))
}

fn each_c10_block() -> EventFilterBoxC10V1 {
    EventFilterBoxC10V1::Pipeline(PipelineEventFilterBoxC10V1::Block(each_block()))
}

#[test]
fn a_trigger_that_needs_no_transaction_is_refused_by_name() {
    fn refusal(filter: impl Into<EventFilterBox>) -> Option<String> {
        let state = state(World::default());
        require_no_trigger(&state.view(), 3, TIME).unwrap();
        add_trigger(&state, filter);
        let view = state.view();
        require_no_trigger(&view, 3, TIME).err()
    }

    // A past time does not come back.
    assert_eq!(refusal(once(EARLIER)), None);
    let refused = [
        // A+1 runs what falls due from the time of A on.
        refusal(once(TIME)),
        refusal(once(TIME * 2)),
        refusal(periodic()),
        refusal(TimeEventFilter::new(ExecutionTime::PreCommit)),
        refusal(PipelineEventFilterBox::from(each_block())),
    ];
    for reason in refused {
        let reason = reason.expect("a trigger that can run in the new blocks");
        assert!(
            reason.starts_with("the Taira cut cannot start at A = 3: triggers of this State"),
            "{reason}"
        );
        assert!(
            reason.contains("the validators signed: cut_probe. "),
            "{reason}"
        );
    }
}

/// The owners are asked to remove these triggers, so a harmless one must not be among them.
// `triggers/report.rs` of the adoption import has the same rule for the old text. Change both
// together.
#[test]
fn only_the_triggers_that_can_run_are_named() {
    let state = state(World::default());
    let time = EventFilterBoxC10V1::Time;
    let blocks = || PipelineEventFilterBox::from(each_block());
    add_named_trigger(&state, "past", true, once(EARLIER));
    add_named_trigger(&state, "off_due", false, periodic());
    add_named_trigger(&state, "off_blocks", false, blocks());
    add_c10_trigger(&state, "c10_past", true, time(once(EARLIER)));
    add_c10_trigger(&state, "c10_off_due", false, time(periodic()));
    add_c10_trigger(&state, "c10_off_blocks", false, each_c10_block());
    assert_eq!(require_no_trigger(&state.view(), 3, TIME), Ok(()));

    add_named_trigger(&state, "due", true, once(TIME));
    add_named_trigger(&state, "blocks", true, blocks());
    add_c10_trigger(&state, "c10_due", true, time(periodic()));
    add_c10_trigger(&state, "c10_blocks", true, each_c10_block());
    let reason = require_no_trigger(&state.view(), 3, TIME).unwrap_err();
    assert!(
        reason.contains("the validators signed: blocks, c10_blocks, due, c10_due. Their owners"),
        "{reason}"
    );
}

/// The runtime then runs only a trigger whose consent is recorded, and these have none. The
/// blocks of the test above run without that rule.
#[test]
fn a_trigger_without_its_required_consent_cannot_run() {
    use crate::runtime::{activate_additions_for_testing, catalog::additions::DEFERRED_CONSENT};
    let state = state(World::default());
    activate_additions_for_testing(&state.world, DEFERRED_CONSENT.module).unwrap();
    add_named_trigger(&state, "due", true, once(TIME));
    add_named_trigger(
        &state,
        "blocks",
        true,
        PipelineEventFilterBox::from(each_block()),
    );
    let filter = EventFilterBoxC10V1::Time(periodic());
    add_c10_trigger(&state, "c10_due", true, filter);
    add_c10_trigger(&state, "c10_blocks", true, each_c10_block());
    assert_eq!(require_no_trigger(&state.view(), 3, TIME), Ok(()));
}
