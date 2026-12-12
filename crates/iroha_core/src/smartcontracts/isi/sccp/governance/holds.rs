//! Parliament progress is limited by authenticated deployment facts. A proven frozen
//! void still needs a clean-history review before releasing historical liabilities.

use super::{Error, controls::ControlCauseV1, refuse, store};
use crate::state::StateTransaction;
use iroha_data_model::sccp::{
    events::{SccpEvent, SccpRevisionForgeryReleasedV1, SccpRevisionQuarantinedV1},
    governance::{
        SccpAttestDeploymentProgressActionV1, SccpDeploymentProgressV1, SccpGovernanceSubjectV1,
        SccpRouteRevisionActionV1,
    },
    native::SccpQuarantineV1,
};

pub(super) fn attest(
    stx: &mut StateTransaction<'_, '_>,
    action: &SccpAttestDeploymentProgressActionV1,
) -> Result<(), Error> {
    let world = &*stx.world;
    let floor = match action.at {
        SccpDeploymentProgressV1::Frozen => u64::MAX,
        SccpDeploymentProgressV1::Generation {
            generation,
            committee_root,
        } => {
            if generation == 0 || generation > *store::committee_current::get(world) {
                return Err(refuse(
                    "attested generation is not a current or past generation",
                ));
            }
            let record = store::committee_generations::get(world, &generation)
                .ok_or_else(|| refuse("attested generation is not retained"))?;
            if record.committee_root != committee_root || !record.is_well_formed() {
                return Err(refuse(
                    "attested committee root differs from the retained generation",
                ));
            }
            generation
        }
    };
    let maximum = store::forgery_max_generation(world);
    let mut route = store::routes::get(world, &action.network)
        .cloned()
        .ok_or_else(|| refuse("attested route does not exist"))?;
    let revision = route
        .revisions
        .get_mut(&action.revision)
        .ok_or_else(|| refuse("attested revision does not exist"))?;
    match action.at {
        // Only a finalized voidFrozen from this deployment sets this bit. A local
        // pause, a frozen light client or a past pin deadline proves no such thing.
        SccpDeploymentProgressV1::Frozen => {
            super::super::risk::require_selected(world)?;
            let proof = super::super::risk::get(world, (action.network, action.revision));
            if !revision.destination_frozen
                || proof.frozen_void_client_revision == 0
                || proof.frozen_void_client_revision
                    != store::governance_revision(
                        world,
                        &SccpGovernanceSubjectV1::LightClient(action.network),
                    )
                || store::light_clients::get(world, &action.network)
                    .is_none_or(|client| client.is_frozen())
            {
                return Err(refuse(
                    "deployment freeze needs a proven frozen void from the current unfrozen client",
                ));
            }
        }
        SccpDeploymentProgressV1::Generation { .. } if floor > revision.forgery_floor => {
            // The proof establishes installation. Parliament separately takes responsibility
            // for reviewing earlier certificates, mints and outstanding obligations.
            super::super::risk::require_selected(world)?;
            let risk = super::super::risk::get(world, (action.network, action.revision));
            let client_revision = store::governance_revision(
                world,
                &SccpGovernanceSubjectV1::LightClient(action.network),
            );
            // Destinations advance monotonically. A newer proof cannot invalidate
            // a pending review or authorize more than its independently checked floor.
            let pin = risk
                .proven_rotation
                .filter(|pin| pin.generation >= floor && pin.is_well_formed())
                .ok_or_else(|| refuse("deployment progress needs a proven rotation"))?;
            if revision.destination_frozen
                || client_revision == 0
                || risk.rotation_client_revision != client_revision
                || store::light_clients::get(world, &action.network)
                    .is_none_or(|client| client.is_frozen())
                || pin.generation > *store::committee_current::get(world)
                || store::committee_generations::get(world, &pin.generation).is_none_or(|record| {
                    !record.is_well_formed()
                        || pin.committee_root != record.committee_root
                        || pin.start_height != record.start_height
                })
            {
                return Err(refuse(
                    "rotation proof differs from retained deployment progress",
                ));
            }
        }
        _ => {}
    }
    let was_held = revision.forgery_held(maximum);
    revision.forgery_floor = if cfg!(all(test, sumeragi_core_mutation = "HC285")) {
        floor
    } else {
        revision.forgery_floor.max(floor)
    };
    let released = was_held && !revision.forgery_held(maximum);
    let floor = revision.forgery_floor;
    store::routes::insert(stx, action.network, route)?;
    if released {
        stx.world
            .emit_events(Some(SccpEvent::RevisionForgeryReleased(
                SccpRevisionForgeryReleasedV1 {
                    network: action.network,
                    revision: action.revision,
                    forgery_floor: floor,
                },
            )));
    }
    Ok(())
}

pub(super) fn quarantine(
    stx: &mut StateTransaction<'_, '_>,
    action: SccpRouteRevisionActionV1,
    cause: ControlCauseV1,
) -> Result<(), Error> {
    let mut route = store::routes::get(&*stx.world, &action.network)
        .cloned()
        .ok_or_else(|| refuse("quarantined route does not exist"))?;
    let revision = route
        .revisions
        .get_mut(&action.revision)
        .ok_or_else(|| refuse("quarantined revision does not exist"))?;
    if !cfg!(all(test, sumeragi_core_mutation = "HC286")) && revision.quarantine.is_some() {
        return Ok(());
    }
    let quarantine = SccpQuarantineV1 {
        certificate_id: cause.certificate_id,
        since_height: stx.block_height(),
    };
    revision.quarantine = Some(quarantine);
    store::routes::insert(stx, action.network, route)?;
    stx.world.emit_events(Some(SccpEvent::RevisionQuarantined(
        SccpRevisionQuarantinedV1 {
            network: action.network,
            revision: action.revision,
            certificate_id: quarantine.certificate_id,
            since_height: quarantine.since_height,
        },
    )));
    Ok(())
}

#[cfg(test)]
#[path = "holds/tests.rs"]
mod tests;
