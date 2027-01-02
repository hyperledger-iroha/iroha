//! The one seam through which SCCP calls Parliament-owned functions (`specs/sccp.md` §4.7,
//! §10.1, §10.2; `specs/parliament_private_ballot_design.md` §11).
//!
//! SCCP reads nothing else of the Parliament's ballot: it parses no certificate internals and
//! never calls the ballot code directly. The positioned pass is Parliament's: SCCP lists its
//! rank-three and pause items into the cursor that owner begins (`ForeignPassOwnerV1`),
//! and reads Parliament's terms of the due predicate through `governance_due`. The binding
//! ballot stays unavailable until the Parliament workstream qualifies and activates it, so
//! the launch gate stays closed. Unavailable latency is never read as zero.

use crate::state::WorldReadOnly;

#[cfg(test)]
pub(crate) use crate::governance::parliament_anonymous::world_pass::{
    NoParliamentV1, run_governance_pass,
};
pub(crate) use crate::governance::parliament_anonymous::{
    pass::GovernancePassItemV1, world_pass::ForeignPassOwnerV1,
};

use crate::{
    execution_attempt::ExecutionAttemptError,
    governance::parliament_anonymous::{
        ballot_capacity, qualification, schedule::latency,
        world_pass::AnonymousPassWorldErrorV1 as PassError,
    },
};

/// The selected family, including the unrestricted creation path and terminal G3 owner.
/// A test operator and the runtime-only bootstrap confer no ballot authority.
pub(super) fn shared_pass_active(
    world: &impl WorldReadOnly,
) -> Result<bool, ExecutionAttemptError<super::Error>> {
    use crate::runtime::{
        catalog::{additions, parliament_runtime_enactment},
        release_catalog,
    };
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1,
        isi::{chain::Keepalive, governance::ProposeSccpRouteGovernance, wire_id_of},
    };
    let selection = world.runtime_selection();
    if parliament_runtime_enactment::require_production_support(selection).is_err() {
        return Ok(false);
    }
    let wire = CreateAnonymousParliamentAttemptV1::WIRE_ID;
    let active = |id| super::risk::executable(selection, id, u64::MAX);
    let Ok(catalog) = release_catalog() else {
        return Ok(false);
    };
    Ok(active(wire)
        && wire_id_of::<ProposeSccpRouteGovernance>().is_some_and(active)
        && wire_id_of::<Keepalive>().is_some_and(active)
        && selection.bindings.iter().any(|binding| {
            binding.wire_id == wire
                && catalog.native_module(&binding.implementation)
                    == Some(additions::PARLIAMENT_ANONYMOUS.module)
        })
        && crate::sumeragi::lanes::routing::read_routing_root_scope(world)
            .map_err(ExecutionAttemptError::Deferred)?
            == Some(SumeragiRootScope::Global))
}

/// The owner-qualified binding ballot is active on this root with a covered policy (§10.2).
/// Local read refusals defer execution and cannot become a negative consensus decision.
pub(crate) fn parliament_binding_ballot_available(
    world: &impl WorldReadOnly,
) -> Result<bool, ExecutionAttemptError<super::Error>> {
    let Some(record) = qualification::qualified_record() else {
        return Ok(false);
    };
    if !shared_pass_active(world)? {
        return Ok(false);
    }
    match ballot_capacity::validated_parameters(world) {
        Ok(ballot) => Ok(record.parameter_bounds.contains(&ballot)),
        Err(PassError::Execution(original)) => Err(ExecutionAttemptError::Deferred(original)),
        Err(error) if error.is_local() => Err(ExecutionAttemptError::Deferred(
            ivm::error::ExecutionDeferral::LocalInvariantViolation.into(),
        )),
        Err(_) => Ok(false),
    }
}

/// The release floor for parameter validation. Absence defers the floor at genesis.
pub(crate) fn release_latency_floor_ms() -> Option<u64> {
    qualification::qualified_record()?
        .service_contract
        .map(|service| service.attempt_latency_ms)
}

/// Recompute the signed bound under the root's current policy and native pulse schedule.
/// A missing contract supplies no authority, even if the ballot itself is qualified.
pub(crate) fn parliament_sccp_attempt_latency_ms(
    world: &impl WorldReadOnly,
    height: u64,
) -> Result<Option<u64>, ExecutionAttemptError<super::Error>> {
    let (Some(record), Some(service)) =
        (qualification::qualified_record(), qualification::service())
    else {
        return Ok(None);
    };
    if !shared_pass_active(world)? {
        return Ok(None);
    }
    latency::qualified_sccp_attempt_latency_ms(world, record, service, height)
}

/// Parliament's terms of `governance_due(parent, h, t)` (`specs/sccp.md` §4.7.3) on the
/// committed parent `world`, whose block time is `committed_time_ms`: a casting clock, an
/// exact-slot draw, the height-progress ticket, a lifecycle item, a closure or an opening
/// with a free casting slot is due at height `next_height` and time `time_ms`.
///
/// Parliament's items run only in the pass of the global chain, so a root whose committed
/// scope is not global has no Parliament due work.
///
/// # Errors
/// As [`governance_due_on_global_root`].
pub(crate) fn governance_due(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
    time_ms: u64,
) -> Result<bool, super::keepalive::DueWorkUnavailable> {
    if crate::sumeragi::lanes::routing::committed_root_scope(world)
        != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    {
        return Ok(false);
    }
    governance_due_on_global_root(world, committed_time_ms, next_height, time_ms)
}

/// [`governance_due`] on the global chain's committed parent `world`.
///
/// A root whose selection does not install the anonymous family has no Parliament item:
/// the answer is `false`, never unavailability. A generation awaiting a slot below
/// `next_height` counts once that slot's pulse is committed. One awaiting the slot of
/// `next_height` itself counts when consensus requires the native pulse at that height, so
/// every valid candidate block carries it (K4); a slot that is no native pulse height never
/// gets a pulse and is no due work.
///
/// # Errors
/// [`super::keepalive::DueWorkUnavailable`] when the selection or the Parliament tables
/// cannot be read as a due set: unavailability is never an empty due set.
pub(crate) fn governance_due_on_global_root(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
    time_ms: u64,
) -> Result<bool, super::keepalive::DueWorkUnavailable> {
    let Some(pulse_available) = pulse_availability(world, next_height)? else {
        return Ok(false);
    };
    crate::governance::parliament_anonymous::world_pass::parliament_due(
        world,
        next_height,
        time_ms,
        committed_time_ms,
        pulse_available,
    )
    .map_err(|_| super::keepalive::DueWorkUnavailable)
}

/// The least block time at which [`governance_due`] holds for the candidate block at
/// `next_height` on the committed parent `world`, whose block time is `committed_time_ms`:
/// Parliament's next-governance-progress time (design §9). `Some(0)` is work due at any
/// time; `None` means that only a committed pulse or a transaction can make Parliament work
/// due, which is never an invented deadline. A root that is not the global chain, or whose
/// selection does not install the family, has none.
///
/// # Errors
/// As [`governance_due_on_global_root`].
pub(crate) fn next_governance_progress_at_ms(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
) -> Result<Option<u64>, super::keepalive::DueWorkUnavailable> {
    if crate::sumeragi::lanes::routing::committed_root_scope(world)
        != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    {
        return Ok(None);
    }
    next_governance_progress_on_global_root(world, committed_time_ms, next_height)
}

/// [`next_governance_progress_at_ms`] on the global chain's committed parent `world`: the
/// least time at which [`governance_due_on_global_root`] holds for `next_height`.
///
/// # Errors
/// As [`governance_due_on_global_root`].
pub(crate) fn next_governance_progress_on_global_root(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
) -> Result<Option<u64>, super::keepalive::DueWorkUnavailable> {
    let Some(pulse_available) = pulse_availability(world, next_height)? else {
        return Ok(None);
    };
    crate::governance::parliament_anonymous::world_pass::parliament_next_due_ms(
        world,
        next_height,
        committed_time_ms,
        pulse_available,
    )
    .map_err(|_| super::keepalive::DueWorkUnavailable)
}

/// Parliament's view of an exact pulse slot for the candidate block at `next_height` on the
/// global chain's committed parent `world`, or `None` when its selection does not install
/// the family. A slot below `next_height` is available once its pulse is committed; the slot
/// of `next_height` itself when consensus requires the native pulse at that height (K4).
fn pulse_availability<'world, W: WorldReadOnly>(
    world: &'world W,
    next_height: u64,
) -> Result<Option<impl Fn(u64) -> bool + 'world>, super::keepalive::DueWorkUnavailable> {
    use mv::storage::StorageReadOnly as _;

    // SPEC: §13.4 HC804 — a root without the family has no Parliament due work.
    let installed = crate::runtime::parliament_anonymous_installed(world.runtime_selection())
        .map_err(|_| super::keepalive::DueWorkUnavailable)?
        || cfg!(all(test, sumeragi_core_mutation = "HC804"));
    if !installed {
        return Ok(None);
    }
    let schedule = world.consensus_schedule();
    let committed = next_height
        .checked_sub(1)
        .filter(|height| *height != 0 && Some(*height) == schedule.tip());
    let carried = committed
        .and_then(|height| schedule.ready_after_tip(height))
        .is_some_and(|config| carries_sortition_pulse(world, &config.epoch, next_height));
    // The parent's authenticated schedule supplies the network for older
    // openings, even if a pending boundary cannot yet name the next seats.
    let pq_network = committed
        .and_then(|height| schedule.ready(height).ok())
        .filter(|config| {
            config.epoch.authorization.beacon
                == iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1::PqV1
        })
        .map(|config| config.epoch.network_id);
    // One chain has one logical beacon session: every committed pulse names its network.
    let session = world
        .global_beacon_pulses()
        .iter()
        .next()
        .map(|(_, pulse)| {
            iroha_data_model::governance::types::BeaconSessionId::for_network_v1(&pulse.network_id)
        });
    Ok(Some(move |slot| {
        if slot == 0 || slot > next_height {
            return false;
        }
        if slot == next_height {
            return carried;
        }
        if let Some(network) = pq_network {
            return crate::beacon::verified_pq_governance_pulse_v1(world, &network, slot).is_some();
        }
        session.is_some_and(|session| {
            world
                .global_beacon_pulse_slots()
                .get(&(session, slot))
                .is_some()
        })
    }))
}

/// The freeze at B−2 is a mandatory control too, but cannot supply randomness.
/// Only the opening at B−1 can make governance work due in the candidate.
fn carries_sortition_pulse(
    world: &impl WorldReadOnly,
    epoch: &iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1,
    height: u64,
) -> bool {
    height > 1
        && height >= epoch.authorization.first_height
        && height.checked_add(1) == Some(epoch.authorization.last_height)
        && crate::sumeragi::epoch_beacon::required(
            iroha_data_model::block::consensus::SumeragiRootScope::Global,
            world,
            epoch,
            height,
        ) == Ok(true)
}

/// The panel owner reads only the ID. The draw issuer checks the original network and carrier.
pub(super) struct PausePulse {
    pub(super) pulse_id: [u8; 32],
    network_id: iroha_data_model::NetworkId,
    height: u64,
}

/// Only the original global execution can authorize a panel. On a PQ root
/// the pristine schedule step admits the verified opening before G0 runs.
/// Neither a historical opening nor an ordinary World overlay is a source.
pub(super) fn original_pause_pulse(state: &crate::state::StateBlock<'_>) -> Option<PausePulse> {
    use crate::state::StateReadOnly;
    use iroha_data_model::block::consensus::SumeragiRootScope;
    let height = state._curr_block.height().get();
    if state.sumeragi_schedule.original_root_scope()? != SumeragiRootScope::Global {
        return None;
    }
    if let Some(pulse) = state.sumeragi_schedule.original_native_pulse() {
        return Some(PausePulse {
            pulse_id: pulse.pulse_id,
            network_id: pulse.network_id,
            height: pulse.height,
        });
    }
    let network_id = *state.network_id();
    let (pulse_id, _) =
        crate::beacon::verified_pq_governance_pulse_v1(&state.world, &network_id, height)?;
    Some(PausePulse {
        pulse_id,
        network_id,
        height,
    })
}

/// Borrowed original parent draw. The external owner enforces the 8 MiB / 65,536
/// citizen ceiling and samples without replacement; fields cannot be asserted by callers.
pub(super) struct PauseDraw<'a, 'world> {
    source: &'a crate::state::WorldBlock<'world>,
    pulse_id: [u8; 32],
    sequence: u64,
    seed: [u8; 32],
    pub(super) members: [Option<&'a iroha_data_model::account::AccountId>; 27],
    pub(super) count: usize,
    pub(super) unavailable:
        Option<iroha_data_model::sccp::events::SccpPausePanelUnavailableReasonV1>,
}
impl<'world> PauseDraw<'_, 'world> {
    pub(super) fn matches(
        &self,
        world: &crate::state::WorldBlock<'world>,
        pulse: [u8; 32],
        sequence: u64,
        seed: [u8; 32],
    ) -> bool {
        core::ptr::eq(self.source, world)
            && self.pulse_id == pulse
            && self.sequence == sequence
            && self.seed == seed
    }
}
/// Authorize exactly the G0 draw of this block. A missing pulse never
/// reaches this function. Local inability to compute a scheduled draw must
/// retry the original overlay, never skip to a different boundary.
pub(super) fn pause_draw<'a, 'world>(
    state: &'a crate::state::StateBlock<'world>,
    pulse_id: [u8; 32],
    sequence: u64,
    seed: [u8; 32],
    k: usize,
) -> Result<PauseDraw<'a, 'world>, crate::execution_attempt::ExecutionDeferred> {
    use crate::{governance::pause_panel::parent_draw, state::StateReadOnly};
    use iroha_data_model::sccp::events::SccpPausePanelUnavailableReasonV1;
    use ivm::error::ExecutionDeferral::LocalInvariantViolation;

    let world = &state.world;
    let pulse = original_pause_pulse(state).ok_or(LocalInvariantViolation)?;
    let parent = state
        .native_execution_tip()
        .ok_or(LocalInvariantViolation)?;
    let expected: [u8; 32] = *iroha_crypto::Hash::new_from_chunks(&[
        b"sccp/pause-panel/v1",
        state.network_id().as_bytes(),
        &pulse.pulse_id,
        &sequence.to_be_bytes(),
    ])
    .as_ref();
    let previous = super::store::pause_panel::get(world).as_ref();
    if pulse_id != pulse.pulse_id
        || pulse.network_id != *state.network_id()
        || parent.root_scope() != iroha_data_model::block::consensus::SumeragiRootScope::Global
        || pulse.height != state._curr_block.height().get()
        || parent.height().checked_add(1) != Some(pulse.height)
        || seed != expected
        || !matches!(k, 5 | 7 | 9)
        || super::store::parameters::get(world)
            .as_ref()
            .map(|p| p.fast_pause_panel_seats as usize)
            != Some(k)
        || previous.is_some_and(|panel| state._curr_block.creation_time_ms < panel.term_ends_at_ms)
        || previous.map_or(Some(1), |panel| panel.panel_seq.checked_add(1)) != Some(sequence)
    {
        return Err(LocalInvariantViolation.into());
    }
    let mut draw = PauseDraw {
        source: world,
        pulse_id,
        sequence,
        seed,
        members: [None; 27],
        count: 0,
        unavailable: None,
    };
    match parent_draw(
        world,
        &state.gov.citizenship_bond_amount,
        parent.creation_time_ms(),
        &seed,
        &mut draw.members[..3 * k],
    ) {
        Ok(Some(count)) => draw.count = count,
        Ok(None) => draw.unavailable = Some(SccpPausePanelUnavailableReasonV1::SnapshotTooLarge),
        Err(error) => {
            return Err(error
                .local_refusal()
                .map_or_else(|| LocalInvariantViolation.into(), Into::into));
        }
    }
    Ok(draw)
}

/// Eligibility for exactly one borrowed World, panel graph and observation time.
/// Only the external Parliament owner may issue it; no DATA constructor exists.
pub(super) struct PauseEligibility<'a, W: crate::state::WorldReadOnly + ?Sized> {
    world: &'a W,
    panel: &'a super::pause_record::PausePanelBody,
    time: u64,
    members: u32,
}
impl<W: crate::state::WorldReadOnly + ?Sized> PauseEligibility<'_, W> {
    pub(super) fn for_original(
        &self,
        world: &W,
        panel: &super::pause_record::PausePanelBody,
        time: u64,
    ) -> Result<u32, super::Error> {
        if !core::ptr::eq(self.world, world)
            || !core::ptr::eq(self.panel, panel)
            || time != self.time
        {
            return Err(super::Error::InvariantViolation(
                "SCCP eligibility observation changed source".into(),
            ));
        }
        Ok(self.members)
    }
}
/// Recompute at every endorsement, certification and enactment. Only the
/// current retained graph may be observed, including at a native query cut.
pub(super) fn pause_eligibility<'a, W: crate::state::WorldReadOnly + ?Sized>(
    world: &'a W,
    panel: &'a super::pause_record::PausePanelBody,
    time: u64,
    minimum_bond: &iroha_primitives::numeric::Quantity,
) -> Result<PauseEligibility<'a, W>, super::Error> {
    let k = super::store::parameters::get(world)
        .as_ref()
        .map(|p| p.fast_pause_panel_seats as usize);
    if !super::store::pause_panel::get(world)
        .as_ref()
        .is_some_and(|stored| core::ptr::eq(&**stored, panel))
        || time < panel.seated_at_ms
        || !k.is_some_and(|k| super::fast_pause::panel_fits(panel, k))
    {
        return Err(super::Error::InvariantViolation(
            "SCCP eligibility requires the current seated panel".into(),
        ));
    }
    let mut members = 0;
    for (i, account) in panel.drawn.iter().enumerate() {
        if crate::governance::pause_panel::eligible_now(world, account, minimum_bond, time) {
            members |= 1_u32 << i;
        }
    }
    Ok(PauseEligibility {
        world,
        panel,
        time,
        members,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pq_opening_supplies_sortition_not_the_freeze_or_boundary() {
        use super::super::test_support::{blank_state, header};
        use iroha_data_model::sumeragi_finality::{
            authenticated_genesis, test_fixtures::NativeFinalityFixture,
        };
        let chain = NativeFinalityFixture::start_pq_beacon("parliament-pq-opening");
        let (epoch, _) = authenticated_genesis(chain.genesis()).unwrap().into_parts();
        let state = blank_state();
        let block = state.block(header(2));
        let last = epoch.authorization.last_height;
        assert!(
            crate::sumeragi::epoch_beacon::required(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
                &block.world,
                &epoch,
                last - 2,
            )
            .unwrap()
        );
        for height in [0, 1, last - 2, last, u64::MAX] {
            assert!(!carries_sortition_pulse(&block.world, &epoch, height));
        }
        assert!(carries_sortition_pulse(&block.world, &epoch, last - 1));
        assert!(original_pause_pulse(&block).is_none());
    }

    #[test]
    fn a_missing_parent_schedule_does_not_announce_a_future_opening() {
        use crate::{
            runtime::{activate_additions_for_testing, catalog::additions::PARLIAMENT_ANONYMOUS},
            state::World,
        };
        let world = World::new();
        activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
        let block = world.block();
        for next in [0, 1, 2, u64::MAX] {
            let available = pulse_availability(&block, next).unwrap().unwrap();
            for slot in [0, 1, next.saturating_sub(1), next, u64::MAX] {
                assert!(!available(slot));
            }
        }
    }

    #[test]
    fn the_binding_ballot_is_unavailable_until_the_parliament_provides_it() {
        use super::super::test_support::{blank_state, header};
        let state = blank_state();
        let block = state.block(header(2));
        assert!(!shared_pass_active(&block.world).unwrap());
        assert!(!parliament_binding_ballot_available(&block.world).unwrap());
        // The Taira network-bootstrap authority is production for runtime upgrades only; it
        // qualifies nothing, so SCCP's launch gate stays closed.
        assert!(
            iroha_data_model::governance::anonymous_ballot::PARLIAMENT_BALLOT_QUALIFICATION_V1
                .is_none()
        );
        assert!(!iroha_data_model::governance::anonymous_ballot::parliament_ballot_qualified_v1());
    }

    #[test]
    fn selected_global_pass_is_distinct_from_binding_authority() {
        use crate::{
            runtime::{activate_additions_for_testing, catalog::additions::PARLIAMENT_ANONYMOUS},
            state::World,
            sumeragi::lanes::routing::test_support::metadata,
        };
        use iroha_data_model::block::consensus::SumeragiRootScope;
        let world = World::new();
        activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
        let mut block = world.block();
        assert!(!shared_pass_active(&block).unwrap());
        block
            .set_parameter_for_testing(metadata(SumeragiRootScope::Global))
            .unwrap();
        assert!(shared_pass_active(&block).unwrap());
        assert!(!parliament_binding_ballot_available(&block).unwrap());
        assert_eq!(parliament_sccp_attempt_latency_ms(&block, 2).unwrap(), None);
        assert!(!super::super::governance::sccp_reconciliation_available(&block).unwrap());
    }

    #[test]
    fn the_attempt_latency_is_unavailable_and_never_zero() {
        use super::super::test_support::{blank_state, header};
        let state = blank_state();
        let block = state.block(header(2));
        assert_eq!(release_latency_floor_ms(), None);
        assert_eq!(
            parliament_sccp_attempt_latency_ms(&block.world, 2).unwrap(),
            None
        );
    }

    #[test]
    fn a_root_without_the_anonymous_family_has_no_parliament_due_work() {
        use crate::smartcontracts::isi::sccp::test_support::{blank_state, header};
        let state = blank_state();
        let block = state.block(header(2));
        for (height, time) in [(1, 0), (2, 1_000), (u64::MAX, u64::MAX)] {
            assert_eq!(
                governance_due(&block.world, Some(0), height, time),
                Ok(false),
                "a root that does not install the anonymous family has no Parliament due work"
            );
            assert_eq!(
                next_governance_progress_at_ms(&block.world, Some(time), height),
                Ok(None),
                "nor a next-governance-progress time"
            );
        }
    }

    #[test]
    fn pause_eligibility_is_bound_to_the_original_world_panel_and_time() {
        use crate::smartcontracts::isi::sccp::{
            pause_record::RetainedSccpPausePanel,
            store,
            test_support::{blank_state, header, sample_pause_panel},
        };
        use iroha_data_model::sccp::params::SccpParametersV1;

        let state = blank_state();
        let mut block = state.block(header(2));
        let minimum = block.gov.citizenship_bond_amount.clone();
        let body = sample_pause_panel(1);
        let now = body.seated_at_ms;
        let retain =
            || RetainedSccpPausePanel::admit(&body, &state.ivm_execution_budget()).unwrap();
        let other = retain();
        {
            let mut tx = block.transaction();
            store::parameters::set(&mut tx, Some(SccpParametersV1::taira_default()));
            store::pause_panel::set(&mut tx, Some(retain()));
            tx.apply();
        }
        let world = &block.world;
        let panel = store::pause_panel::get(world).as_ref().unwrap();
        assert!(pause_eligibility(world, panel, now - 1, &minimum).is_err());
        assert!(pause_eligibility(world, &other, now, &minimum).is_err());
        let observed = pause_eligibility(world, panel, now, &minimum).unwrap();
        assert_eq!(observed.for_original(world, panel, now).unwrap(), 0);
        assert!(observed.for_original(world, panel, now + 1).is_err());
        assert!(observed.for_original(world, &other, now).is_err());
        let second = blank_state();
        let second_block = second.block(header(2));
        assert!(
            observed
                .for_original(&second_block.world, panel, now)
                .is_err()
        );
    }

    #[test]
    fn unavailable_pause_authorities_never_supply_an_empty_draw_or_eligibility() {
        use crate::smartcontracts::isi::sccp::test_support::{
            blank_state, header, sample_pause_panel,
        };
        let state = blank_state();
        let block = state.block(header(2));
        assert!(pause_draw(&block, [1; 32], 1, [2; 32], 9).is_err());
        let panel = super::super::pause_record::RetainedSccpPausePanel::admit(
            &sample_pause_panel(1),
            &state.ivm_execution_budget(),
        )
        .unwrap();
        assert!(
            pause_eligibility(
                &block.world,
                &panel,
                8000,
                &block.gov.citizenship_bond_amount
            )
            .is_err()
        );
    }
}
