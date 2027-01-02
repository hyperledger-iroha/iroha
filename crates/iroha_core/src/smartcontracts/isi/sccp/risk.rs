//! Admission and release controls for the governed SCCP risk implementation.
//! Restrict new exposure without blocking evidence, refunds or existing redemptions.
use super::{Error, escrow, hold, liability, light_clients, outbound_seats::OutboundSeats, store};
use crate::{
    runtime::{catalog::additions::SCCP_RISK, release_catalog},
    smartcontracts::isi::staking::validator_tenure_contains_height,
    state::{
        StateTransaction, WorldReadOnly, WorldTransaction, public_lane_stake_share_matches_key,
        public_lane_validator_record_matches_key,
    },
};
use iroha_data_model::{
    bridge::SccpNetworkV1,
    runtime::definition::{DefinitionDescriptorV1, EntrypointV1, RootSelectionV1},
    sccp::{
        escrow::sccp_taira_xor_asset_definition_id,
        inbound::SccpInboundRecordV1,
        registry::{SccpRouteActivationV1, SccpRouteRevisionV1},
        risk::{SccpRiskV1, risk_key},
    },
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::numeric::QuantityAccumulator;
use mv::storage::StorageReadOnly as _;

mod continuity;
pub(super) use continuity::{executable, permits_reconciliation};

type Key = (SccpNetworkV1, u32);
/// Liability-day length shared by release admission and snapshot validation.
pub(crate) const DAY_MS: u64 = 86_400_000;

fn refuse(reason: &'static str) -> Error {
    Error::InvariantViolation(reason.into())
}

/// All monetary entry points must move together with both accounting tables.
pub(crate) fn selected(selection: &RootSelectionV1) -> bool {
    selection_status(selection) == Some(true)
}

/// A partial selection cannot own obligations. The implementation identity may change
/// with a services profile, but every wire must retain one common authorized owner.
pub(crate) fn selection_status(selection: &RootSelectionV1) -> Option<bool> {
    let catalog = release_catalog().ok()?;
    let mut owner = None;
    let mut count = 0;
    for wire in SCCP_RISK.rebinds.iter().chain(SCCP_RISK.instructions) {
        let Ok(index) = selection
            .bindings
            .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
        else {
            continue;
        };
        let binding = &selection.bindings[index];
        let id = binding.implementation;
        if catalog.native_module(&id) != Some(SCCP_RISK.module) {
            continue;
        }
        // The wire is stable, but the exact interface commits to its family's events.
        // Only the selected implementation's own compiled entry points are admissible.
        let DefinitionDescriptorV1::Implementation(native) = catalog.definitions.get(&id)? else {
            return None;
        };
        if owner.is_some_and(|other| other != id)
            || selection.active.binary_search(&id).is_err()
            || selection.active.binary_search(&binding.interface).is_err()
            || native.services_profile != selection.services_profile
            || !matches!(&native.entrypoint, EntrypointV1::Instructions(interfaces)
                if interfaces.binary_search(&binding.interface).is_ok())
            || !matches!(catalog.definitions.get(&binding.interface),
                Some(DefinitionDescriptorV1::Interface(interface)) if interface.wire_id == *wire)
        {
            return None;
        }
        owner = Some(id);
        count += 1;
    }
    if count == 0 {
        return Some(false);
    }
    let addition = catalog
        .additions
        .iter()
        .find(|a| a.module == SCCP_RISK.module)?;
    (count == SCCP_RISK.rebinds.len() + SCCP_RISK.instructions.len()
        && addition
            .storage
            .values()
            .all(|id| selection.installed_storage.binary_search(id).is_ok()))
    .then_some(true)
}

/// Do not start a fresh ledger over legacy obligations or remove one while it is needed.
pub(crate) fn preserves_obligations(
    world: &(impl WorldReadOnly + ?Sized),
    successor: &RootSelectionV1,
) -> bool {
    let (Some(was_selected), Some(will_select)) = (
        selection_status(world.runtime_selection()),
        selection_status(successor),
    ) else {
        return false;
    };
    if !was_selected && !will_select {
        return true;
    }
    if !was_selected
        && (store::inbound_messages::iter(world).next().is_some()
            || store::outbound_messages::iter(world).next().is_some()
            || world.sccp_reconciliations().iter().next().is_some()
            || world.sccp_release_at().iter().next().is_some()
            || world.sccp_pending_counts().iter().next().is_some()
            || world.sccp_pending_refund_amount().iter().next().is_some()
            || store::routes::iter(world).any(|(_, route)| {
                route.stranded != 0 || route.revisions.values().any(|r| r.liability != 0)
            }))
    {
        return false;
    }
    continuity::preserves(world, successor, will_select)
}

pub(in crate::smartcontracts::isi) fn require_selected(
    world: &(impl WorldReadOnly + ?Sized),
) -> Result<(), Error> {
    if !selected(world.runtime_selection()) {
        return Err(refuse("SCCP risk accounting is not selected"));
    }
    Ok(())
}

/// Direct execution consumers must also respect a restricted or absent new wire.
fn require_recovery_wire(
    selection: &RootSelectionV1,
    wire: &str,
    height: u64,
) -> Result<(), Error> {
    if selected(selection) && continuity::executable(selection, wire, height) {
        return Ok(());
    }
    Err(refuse(
        "SCCP recovery instruction is not selected or is restricted",
    ))
}

pub(super) fn require_funding_selected(stx: &StateTransaction<'_, '_>) -> Result<(), Error> {
    require_recovery_wire(
        stx.world.runtime_selection(),
        iroha_data_model::isi::sccp::FundSccpReconciliationV1::WIRE_ID,
        stx.block_height(),
    )
}

pub(super) fn require_rotation_selected(stx: &StateTransaction<'_, '_>) -> Result<(), Error> {
    require_recovery_wire(
        stx.world.runtime_selection(),
        iroha_data_model::isi::sccp::ProveSccpRotationV1::WIRE_ID,
        stx.block_height(),
    )
}

pub(super) fn get(world: &(impl WorldReadOnly + ?Sized), key: Key) -> SccpRiskV1 {
    world
        .sccp_risk()
        .get(&risk_key(key.0, key.1))
        .copied()
        .unwrap_or_default()
}

pub(super) fn put(
    stx: &mut StateTransaction<'_, '_>,
    key: Key,
    value: SccpRiskV1,
) -> Result<(), Error> {
    require_selected(&*stx.world)?;
    stx.world.sccp_risk.insert(risk_key(key.0, key.1), value);
    Ok(())
}

/// Record once, even when the initial attempt fails for reasons unrelated to rate limiting.
pub(super) fn enroll(stx: &mut StateTransaction<'_, '_>, id: [u8; 32]) -> Result<(), Error> {
    let world = &*stx.world;
    require_selected(world)?;
    let grace = store::parameters::get(world)
        .as_ref()
        .ok_or_else(|| refuse("missing SCCP parameters"))?
        .forgery_evidence_grace_ms;
    let unlock = store::liability_clock::get(world)
        .checked_add(grace)
        .ok_or_else(|| refuse("SCCP release time overflow"))?;
    let key = hex::encode(id);
    if world.sccp_release_at().get(&key).is_some() {
        return Err(refuse("SCCP proof is already enrolled"));
    }
    stx.world.sccp_release_at.insert(key, unlock);
    Ok(())
}

pub(super) fn discharged(stx: &mut StateTransaction<'_, '_>, id: [u8; 32]) -> Result<(), Error> {
    require_selected(&*stx.world)?;
    stx.world
        .sccp_release_at
        .remove(hex::encode(id))
        .ok_or_else(|| refuse("missing SCCP proof enrollment"))?;
    Ok(())
}

/// Counting the whole previous liability day overestimates every overlapping 24h interval.
/// This bounds retained work independently of the number and timing of payments.
pub(crate) fn rotate(mut risk: SccpRiskV1, lc: u64) -> Option<SccpRiskV1> {
    let day = lc / DAY_MS;
    match day.checked_sub(risk.release_day)? {
        0 => return Some(risk),
        1 => risk.released_previous = risk.released_today,
        _ => risk.released_previous = 0,
    }
    risk.released_today = 0;
    risk.release_day = day;
    Some(risk)
}

/// The value release pacing is measured against (§9.11): what the revision had locked when the
/// paced days began. A deployment's own cap still binds when it is lower.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReleaseBacking {
    /// The deployment's immutable cap.
    cap: u128,
    /// Taira units still locked for the revision, this payment included.
    liability: u128,
}

/// Pacing never measures against less than 10 000 whole units, so 1 000 can always leave at once.
const MIN_RELEASE_BACKING: u128 = 10_000 * 1_000_000_000;

impl ReleaseBacking {
    pub(crate) fn of(revision: &SccpRouteRevisionV1) -> Self {
        Self {
            cap: revision.max_wrapped_supply,
            liability: revision.liability,
        }
    }

    /// Releases of the paced days left the escrow, so they are added back to what is locked now.
    fn units(self, released: u128) -> u128 {
        self.liability
            .saturating_add(released)
            .max(MIN_RELEASE_BACKING)
            .min(self.cap)
    }
}

pub(super) fn permits(
    risk: SccpRiskV1,
    lc: u64,
    unlock: Option<u64>,
    backing: ReleaseBacking,
    amount: u128,
) -> bool {
    let (Some(risk), Some(unlock)) = (rotate(risk, lc), unlock) else {
        return false;
    };
    let Some(released) = risk.released_previous.checked_add(risk.released_today) else {
        return false;
    };
    let whole = backing.units(released);
    let limit = if lc >= unlock { whole } else { whole / 10 };
    released
        .checked_add(amount)
        .is_some_and(|total| total <= limit)
}

/// Keep the canonical lowercase State key on the stack for all release reads.
/// Only a write needs to retain an owned key beyond this lookup.
pub(super) fn release_time(id: &[u8; 32], lookup: impl FnOnce(&str) -> Option<u64>) -> Option<u64> {
    let mut key = [0; 64];
    hex::encode_to_slice(id, &mut key).expect("two hexadecimal digits per byte");
    lookup(std::str::from_utf8(&key).expect("hexadecimal digits are ASCII"))
}

pub(super) fn release_allowed(
    stx: &StateTransaction<'_, '_>,
    record: &SccpInboundRecordV1,
    amount: u128,
    id: [u8; 32],
) -> Result<bool, Error> {
    let world = &*stx.world;
    require_selected(world)?;
    let backing = store::routes::get(world, &record.network)
        .and_then(|r| r.revisions.get(&record.revision))
        .map(ReleaseBacking::of)
        .ok_or_else(|| refuse("missing SCCP revision"))?;
    Ok(permits(
        get(world, (record.network, record.revision)),
        *store::liability_clock::get(world),
        release_time(&id, |key| world.sccp_release_at().get(key).copied()),
        backing,
        amount,
    ))
}

pub(super) fn record_release(
    stx: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
    amount: u128,
) -> Result<(), Error> {
    let world = &*stx.world;
    let key = (network, revision);
    let mut value = rotate(get(world, key), *store::liability_clock::get(world))
        .ok_or_else(|| refuse("SCCP liability clock regressed"))?;
    value.released_today = value
        .released_today
        .checked_add(amount)
        .ok_or_else(|| refuse("SCCP gross release overflow"))?;
    put(stx, key, value)
}

/// Do not admit a lock whose normal refund horizon already exceeds compiled support.
/// `amount` is the value this operation adds to what every route has locked.
pub(super) fn check_new_exposure(
    stx: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
    amount: u128,
) -> Result<(), Error> {
    let now = stx.block_unix_timestamp_ms();
    let profiles = light_clients::executing_profiles(stx)?;
    if !light_clients::usable_in_transaction(stx, &profiles, network)? {
        return Err(refuse("the SCCP light client is not usable"));
    }
    let world = &*stx.world;
    let params = store::parameters::get(world)
        .as_ref()
        .ok_or_else(|| refuse("missing SCCP parameters"))?;
    let horizon = now
        .checked_add(params.outbound_ttl_ms)
        .and_then(|end| end.checked_add(params.forgery_evidence_grace_ms))
        .ok_or_else(|| refuse("SCCP refund horizon overflow"))?;
    if profiles
        .supported_until_ms(network.source_chain())
        .is_none_or(|end| end <= horizon)
    {
        return Err(refuse(
            "SCCP verifier support ends before the refund horizon",
        ));
    }
    require_selected(world)?;
    if !continuity::permits_exposure(world) {
        return Err(refuse("SCCP completion instructions are unavailable"));
    }
    let candidate = store::routes::get(world, &network)
        .and_then(|r| r.revisions.get(&revision))
        .ok_or_else(|| refuse("missing SCCP revision"))?;
    if candidate.destination_paused
        || candidate.destination_frozen
        || hold::forgery_or_quarantine(world, candidate)
    {
        return Err(refuse("SCCP destination is held"));
    }
    check_collateral(world, (network, revision), amount)
}

/// A single coalition can affect several destinations. Compare the value locked for all of them,
/// with the value being added, with each reachable committee independently. A destination's own
/// cap is not counted: it may be unbounded, and only locked value can leave Taira. Locked value
/// adds up in Taira units whatever the route's asset: no on-chain price converts KUSD, so one
/// KUSD needs the bond of one XOR (§9.11). Never count delegation, pending exits or the same
/// registration twice within a committee.
fn check_collateral(
    world: &WorldTransaction<'_, '_>,
    candidate: Key,
    amount: u128,
) -> Result<(), Error> {
    let unavailable = || refuse("SCCP self-bonded XOR collateral is unavailable");
    let seats = OutboundSeats::read(world).map_err(|error| {
        world.attempt_error_to_instruction_error(error.map_rejection(|()| unavailable()))
    })?;
    let policy = world
        .parameters()
        .staking_policy()
        .ok_or_else(unavailable)?;
    if policy.stake_asset_id != sccp_taira_xor_asset_definition_id() {
        return Err(unavailable());
    }
    let current = *store::committee_current::get(world);
    let lc = *store::liability_clock::get(world);
    let mut first = u64::MAX;
    let mut total = amount;
    for (network, route) in store::routes::iter(world) {
        for (id, r) in &route.revisions {
            if r.activation == SccpRouteActivationV1::Retired
                || (r.activation == SccpRouteActivationV1::Staged && (*network, *id) != candidate)
            {
                continue;
            }
            first = first.min(r.forgery_floor);
            total = total.checked_add(r.liability).ok_or_else(unavailable)?;
        }
    }
    if first > current || store::committee_generations::get(world, &current).is_none() {
        return Err(unavailable());
    }
    let required = escrow::unit_quantity(total)?;
    // Storage admission and snapshot restoration validate generation structure, including
    // subgroup membership. Ordinary locks must not re-run BLS verification for every
    // retained key. A heartbeat with the same bindings also shares this invocation's
    // stake read until the earliest registration exit. With identical bindings,
    // later starts can only add eligible lots to the original self-bonded floor.
    let mut covered: Option<(
        &super::generation_record::RetainedSccpGeneration,
        Option<u64>,
    )> = None;
    let last_offence = store::forgery_max_generation(world);
    for (id, generation) in store::committee_generations::range(world, first..=current) {
        if !generation.is_liable(current, lc) {
            continue;
        }
        if last_offence.is_some_and(|max| *id <= max) || generation.generation != *id {
            return Err(unavailable());
        }
        if let Some((prior, exit)) = covered
            && generation.start_height >= prior.start_height
            && exit.is_none_or(|end| generation.start_height < end)
            && generation.committee_root == prior.committee_root
            && generation.members == prior.members
        {
            continue;
        }
        let mut earliest_exit: Option<u64> = None;
        let count = generation.keys.len();
        if !(4..=31).contains(&count) || (count - 1) % 3 != 0 || generation.members.len() != count {
            return Err(unavailable());
        }
        // A rotation can lift the forgery hold before the old slash runs. An
        // identical heartbeat still has the same prior cuts: all priced
        // generations are strictly above the maximum recorded offence.
        let pending =
            liability::prior_pending_cuts(world, *id, &generation.members, || Ok(()), unavailable)?;
        let mut losses = [QuantityAccumulator::zero(); 31];
        for (i, member) in generation.members.iter().enumerate() {
            let member = member.as_ref().ok_or_else(unavailable)?;
            if member.lane_id != LaneId::SINGLE
                || generation.members[..i]
                    .iter()
                    .flatten()
                    .any(|other| other.validator == member.validator)
            {
                return Err(unavailable());
            }
            let key = (member.lane_id, member.validator.clone());
            let record = world
                .public_lane_validators()
                .get(&key)
                .ok_or_else(unavailable)?;
            if seats.key(&record.peer_id) != Some(&generation.keys[i])
                || !public_lane_validator_record_matches_key(&key, record)
                || record.activation_height != member.activation_height
                || record.stake_account != record.validator
                || !validator_tenure_contains_height(record, generation.start_height)
                    .map_err(|_| unavailable())?
            {
                return Err(unavailable());
            }
            if let Some(end) = record.deactivation_height {
                earliest_exit = Some(earliest_exit.map_or(end, |previous| previous.min(end)));
            }
            let share_key = (key.0, key.1.clone(), key.1);
            let share = world
                .public_lane_stake_shares()
                .get(&share_key)
                .ok_or_else(unavailable)?;
            if !public_lane_stake_share_matches_key(&share_key, share)
                || record.self_stake != share.bonded
            {
                return Err(unavailable());
            }
            share.validate_lots().map_err(|_| unavailable())?;
            for (start, lot) in share.lots.range(..=generation.start_height) {
                if *start > pending[i] {
                    losses[i].try_add(lot).map_err(|_| unavailable())?;
                }
            }
            losses[i]
                .try_scale_xor_basis_points(policy.max_slash_bps)
                .map_err(|_| unavailable())?;
        }
        losses[..count].sort_unstable_by(QuantityAccumulator::cmp_value);
        let mut floor = QuantityAccumulator::zero();
        for loss in &losses[..=(count - 1) / 3] {
            floor.try_add_accumulator(loss).map_err(|_| unavailable())?;
        }
        covered = Some((generation, earliest_exit));
        if floor.cmp_quantity(&required).is_lt() {
            return Err(refuse(
                "aggregate SCCP locked value exceeds the weakest reachable self-bonded coalition",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_accounting_is_atomic_and_cannot_strand_a_live_route() {
        use crate::smartcontracts::isi::sccp::test_support::{
            blank_state, header, install_value_route,
        };
        let state = blank_state();
        let baseline = state.world.runtime_selection.view().get().clone();
        assert_eq!(selection_status(&baseline), Some(false));
        crate::runtime::activate_additions_for_testing(&state.world, SCCP_RISK.module).unwrap();
        let mut block = state.block(header(1));
        let mut stx = block.transaction();
        let mut partial = stx.world.runtime_selection().clone();
        assert_eq!(selection_status(&partial), Some(true));
        use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
        require_funding_selected(&stx).unwrap();
        require_rotation_selected(&stx).unwrap();
        for wire in SCCP_RISK.instructions {
            assert!(require_recovery_wire(&baseline, wire, 1).is_err());
            let entry = partial
                .bindings
                .iter()
                .find(|b| b.wire_id == *wire)
                .unwrap();
            for definition in [entry.interface, entry.implementation] {
                let mut restricted = partial.clone();
                restricted.restrictions.push(RestrictionEntryV1 {
                    definition,
                    restriction: RestrictionV1::Disabled(1),
                });
                restricted.restrictions.sort_unstable();
                assert!(require_recovery_wire(&restricted, wire, 1).is_err());
            }
            let mut missing = partial.clone();
            missing.bindings.retain(|b| b.wire_id != *wire);
            assert_eq!(selection_status(&missing), None);
        }
        partial
            .bindings
            .retain(|b| b.wire_id != SCCP_RISK.rebinds[0]);
        assert_eq!(selection_status(&partial), None);
        assert!(!preserves_obligations(&*stx.world, &partial));
        assert!(preserves_obligations(&*stx.world, &baseline));
        install_value_route(
            &mut stx,
            SccpNetworkV1::EthereumMainnet,
            1,
            SccpRouteActivationV1::InboundOnly,
            100,
        );
        assert!(!preserves_obligations(&*stx.world, &baseline));
    }

    #[test]
    fn heartbeat_coverage_requires_each_original_tenure_and_the_weakest_live_generation() {
        use crate::smartcontracts::isi::sccp::test_support::{
            ONE_XOR, authority, blank_state, header, initialize_route_escrows,
            install_exposure_fixture, install_generation, install_value_route,
            sample_generation_at,
        };
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(4));
        let mut stx = block.transaction();
        let network = SccpNetworkV1::EthereumMainnet;
        let route = store::routes::get(&*stx.world, &network).expect("genesis route");
        assert!(route.revisions.is_empty());
        assert_eq!(
            route.escrow,
            escrow::escrow_account(&state.network_id, network).unwrap()
        );
        assert!(stx.world.account(&route.escrow).is_ok());
        install_value_route(
            &mut stx,
            network,
            1,
            SccpRouteActivationV1::Bidirectional,
            100 * ONE_XOR,
        );
        install_exposure_fixture(&mut stx, network);
        let mut next = sample_generation_at(2, 3);
        next.members = store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .members
            .clone();
        install_generation(&mut stx, 2, &next).unwrap();
        store::committee_current::set(&mut stx, 2);
        let key = (LaneId::SINGLE, authority(50));
        check_collateral(&*stx.world, (network, 1), 100 * ONE_XOR).expect("two tenures covered");
        for id in [50, 51] {
            let share = stx
                .world
                .public_lane_stake_shares
                .get_mut(&(LaneId::SINGLE, authority(id), authority(id)))
                .unwrap();
            let later = share
                .bonded
                .checked_sub(&iroha_primitives::numeric::Quantity::one())
                .unwrap();
            share.lots = [(1, iroha_primitives::numeric::Quantity::one()), (2, later)].into();
        }
        check_collateral(&*stx.world, (network, 1), 100 * ONE_XOR)
            .expect_err("post-generation top-ups cannot secure a still-liable older generation");
        for id in [50, 51] {
            let share = stx
                .world
                .public_lane_stake_shares
                .get_mut(&(LaneId::SINGLE, authority(id), authority(id)))
                .unwrap();
            share.lots = [(1, share.bonded.clone())].into();
        }
        check_collateral(&*stx.world, (network, 1), 100 * ONE_XOR)
            .expect("original collateral restored");
        stx.world
            .public_lane_validators
            .get_mut(&key)
            .unwrap()
            .deactivation_height = Some(3);
        check_collateral(&*stx.world, (network, 1), 100 * ONE_XOR)
            .expect_err("heartbeat crosses a registration exit");
        stx.world
            .public_lane_validators
            .get_mut(&key)
            .unwrap()
            .deactivation_height = None;
        let mut previous = sample_generation_at(1, 1);
        previous.members = next.members.clone();
        previous.members[0] = None;
        install_generation(&mut stx, 1, &previous).unwrap();
        check_collateral(&*stx.world, (network, 1), 100 * ONE_XOR)
            .expect_err("a fully backed current committee cannot cover missing prior custody");
        store::liability_clock::set(
            &mut stx,
            previous.liable_until_lc + previous.progress_cap_ms + 1,
        );
        check_collateral(&*stx.world, (network, 1), 100 * ONE_XOR)
            .expect("expired generation is no longer liable");
    }

    #[test]
    fn one_pass_prices_bls_voters_and_the_ml_dsa_voters_that_took_over_their_keys() {
        use crate::smartcontracts::isi::sccp::test_support::{
            ONE_XOR, authority, blank_state, header, initialize_route_escrows,
            install_exposure_fixture, install_generation, install_seats, install_value_route,
            ml_dsa_voters, sample_generation_at,
        };
        use iroha_model_base::peer::PeerId;
        let state = blank_state();
        initialize_route_escrows(&state);
        let mut block = state.block(header(4));
        let mut stx = block.transaction();
        let route = (SccpNetworkV1::EthereumMainnet, 1);
        let value = 100 * ONE_XOR;
        install_value_route(
            &mut stx,
            route.0,
            route.1,
            SccpRouteActivationV1::Bidirectional,
            value,
        );
        install_exposure_fixture(&mut stx, route.0);
        // Generation 2 has the keys of generation 1, other voters and other owners.
        let voters = ml_dsa_voters(4);
        let mut next = sample_generation_at(2, 3);
        next.members = store::committee_generations::get(&*stx.world, &1)
            .unwrap()
            .members
            .clone();
        for ((member, voter), owner) in next.members.iter_mut().zip(&voters).zip(60..) {
            let member = member.as_mut().unwrap();
            let owner = authority(owner);
            let former = core::mem::replace(&mut member.validator, owner.clone());
            let registrations = &mut stx.world.public_lane_validators;
            let key = (LaneId::SINGLE, former.clone());
            let mut record = registrations.get(&key).unwrap().clone();
            record.validator = owner.clone();
            record.stake_account = owner.clone();
            record.peer_id = voter.clone();
            registrations.insert((LaneId::SINGLE, owner.clone()), record);
            let shares = &mut stx.world.public_lane_stake_shares;
            let key = (LaneId::SINGLE, former.clone(), former);
            let mut share = shares.get(&key).unwrap().clone();
            share.validator = owner.clone();
            share.staker = owner.clone();
            shares.insert((LaneId::SINGLE, owner.clone(), owner), share);
        }
        install_generation(&mut stx, 2, &next).unwrap();
        store::committee_current::set(&mut stx, 2);
        check_collateral(&*stx.world, route, value).expect_err("the voters have no seats");
        install_seats(&mut stx, &voters, &next.keys);
        check_collateral(&*stx.world, route, value).expect("both generations are covered");

        let vote = |stx: &mut StateTransaction<'_, '_>, voter: &PeerId| {
            stx.world
                .public_lane_validators
                .get_mut(&(LaneId::SINGLE, authority(60)))
                .unwrap()
                .peer_id = voter.clone();
        };
        vote(&mut stx, &voters[1]);
        check_collateral(&*stx.world, route, value).expect_err("the key of another seat");
        let unseated = ml_dsa_voters(5)
            .into_iter()
            .find(|voter| !voters.contains(voter))
            .unwrap();
        vote(&mut stx, &unseated);
        check_collateral(&*stx.world, route, value).expect_err("a voter without a seat");
        vote(&mut stx, &voters[0]);
        check_collateral(&*stx.world, route, value).expect("the seated voter");
    }

    #[test]
    fn rotation_above_a_pending_slash_prices_only_uncontested_self_bond() {
        use crate::smartcontracts::isi::sccp::test_support::{
            ONE_XOR, authority, blank_state, header, initialize_route_escrows,
            install_exposure_with_bond, install_generation, install_value_route,
            sample_generation_at,
        };
        use iroha_data_model::block::consensus::EvidencePenaltyStatus;
        use iroha_primitives::numeric::Quantity;

        let mut state = blank_state();
        initialize_route_escrows(&state);
        let (id, prior) = liability::tests::first_generation_claim(&mut state.world);
        let mut block = state.block(header(4));
        let mut stx = block.transaction();
        let network = SccpNetworkV1::EthereumMainnet;
        let candidate = (network, 1);
        install_value_route(
            &mut stx,
            network,
            1,
            SccpRouteActivationV1::Bidirectional,
            75 * ONE_XOR,
        );
        install_exposure_with_bond(&mut stx, network, 100 * ONE_XOR, 5_000);
        let mut next = sample_generation_at(2, 2);
        next.members = prior.members.clone();
        install_generation(&mut stx, 1, &prior).unwrap();
        install_generation(&mut stx, 2, &next).unwrap();
        store::committee_current::set(&mut stx, 2);
        store::raise_forgery_max_generation(&mut stx, 1);
        let mut route = store::routes::get(&*stx.world, &network).unwrap().clone();
        route.revisions.get_mut(&1).unwrap().forgery_floor = 2;
        store::routes::insert(&mut stx, network, route).unwrap();
        store::liability_clock::set(&mut stx, prior.liable_until_lc + prior.progress_cap_ms + 1);
        check_collateral(&*stx.world, candidate, 75 * ONE_XOR)
            .expect_err("the old pending penalty still encumbers the first member's bond");

        let key = (LaneId::SINGLE, authority(50), authority(50));
        let half = Quantity::from(50_u32);
        stx.world
            .public_lane_stake_shares
            .get_mut(&key)
            .unwrap()
            .lots = [(1, half.clone()), (2, half.clone())].into();
        check_collateral(&*stx.world, candidate, 75 * ONE_XOR)
            .expect("the later 50 and the next member's 100 cover 75 locked");

        // The old penalty has now consumed half of the original 100. Price
        // the actual surviving lot, without reserving its old prefix again.
        let mut evidence = stx.world.consensus_evidence.get(&id).unwrap().clone();
        evidence.penalty_status = EvidencePenaltyStatus::Applied { height: 4 };
        stx.world
            .consensus_evidence
            .try_insert_admitted(id, evidence)
            .expect("admit the applied penalty")
            .expect("the pending penalty exists");
        let share = stx.world.public_lane_stake_shares.get_mut(&key).unwrap();
        share.lots = [(1, half.clone())].into();
        share.bonded = half.clone();
        let record = stx
            .world
            .public_lane_validators
            .get_mut(&(key.0, key.1))
            .unwrap();
        record.self_stake = half.clone();
        record.total_stake = half;
        check_collateral(&*stx.world, candidate, 75 * ONE_XOR)
            .expect("only remaining custody is priced");
        stx.world
            .consensus_evidence
            .try_remove_admitted(id)
            .expect("admit removal of the penalty record")
            .expect("the applied penalty exists");
        check_collateral(&*stx.world, candidate, 75 * ONE_XOR)
            .expect_err("missing prior penalty disposition");
    }

    #[test]
    fn splitting_and_day_boundaries_do_not_restore_release_capacity() {
        let mut risk = SccpRiskV1::default();
        let capped = ReleaseBacking {
            cap: 100,
            liability: 100,
        };
        assert!(permits(risk, 0, Some(10), capped, 10));
        assert!(!permits(risk, 0, Some(10), capped, 11));
        risk.released_today = 10;
        assert!(!permits(risk, 1, Some(10), capped, 1));
        assert!(permits(risk, 10, Some(10), capped, 90));
        risk.released_today = 100;
        assert!(!permits(risk, DAY_MS, Some(10), capped, 1));
        assert!(permits(risk, 2 * DAY_MS, Some(10), capped, 100));
        assert!(!permits(risk, 2 * DAY_MS, None, capped, 1));
        risk.release_day = 1;
        assert!(!permits(risk, 0, Some(0), capped, 1));
        risk.released_today = u128::MAX;
        let unbounded = ReleaseBacking {
            cap: u128::MAX,
            liability: u128::MAX,
        };
        assert!(!permits(risk, DAY_MS, Some(1), unbounded, 1));
    }

    #[test]
    fn a_destination_without_a_cap_is_paced_by_the_value_it_has_locked() {
        const XOR: u128 = 1_000_000_000;
        let backing = |liability| ReleaseBacking {
            cap: (1 << 96) - 1,
            liability,
        };
        let mut risk = SccpRiskV1::default();
        // A small route can always return one full default transfer at once, and no more.
        assert!(permits(
            risk,
            0,
            Some(10),
            backing(1_000 * XOR),
            1_000 * XOR
        ));
        assert!(!permits(
            risk,
            0,
            Some(10),
            backing(5_000 * XOR),
            1_000 * XOR + 1
        ));
        // A large one returns a tenth of what it held, however the payments are split.
        assert!(permits(
            risk,
            0,
            Some(10),
            backing(50_000 * XOR),
            5_000 * XOR
        ));
        risk.released_today = 5_000 * XOR;
        assert!(!permits(risk, 0, Some(10), backing(45_000 * XOR), 1));
        // Once the proof has aged, everything still locked can leave.
        assert!(permits(
            risk,
            10,
            Some(10),
            backing(45_000 * XOR),
            45_000 * XOR
        ));
    }
}
