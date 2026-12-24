//! Five independent, affirmative Parliament decisions on one disposable Global root.
//! The release daemon must reject the exact local bootstrap on a stopped copy.
//! Only the single-genesis campaign daemon can continue that deployment.

use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha_core::runtime::{release_catalog, stock_replay};
use iroha_crypto::Hash;
use iroha_data_model::{
    governance::anonymous_ballot::{
        RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1, RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
    },
    runtime::{
        lifecycle::{ChangeSetStatusV1, ChangeSetV1},
        lifecycle_binding_owners,
    },
};

use super::{
    Fixture,
    bootstrap::{self, governed},
    decision, policy, settlement, stock,
};
use crate::{record, same_certified_block, selection, tip};

const C10: &str = "iroha.runtime.ivm_c10.v1";
const LIFECYCLE: &str = "iroha.runtime.lifecycle.v1";

/// Later votes must keep the original G3 service and both C10 bindings.
fn check_selected(f: &Fixture, c10: bool, kernel: bool) -> Result<()> {
    let catalog = release_catalog()?;
    for peer in f.network.validators() {
        let selected = selection(peer)?;
        let owners = lifecycle_binding_owners(&selected)
            .ok_or_else(|| eyre!("inconsistent registration or service owners"))?;
        ensure!(
            owners.parliament.is_some()
                && owners.c10.is_some() == c10
                && owners.kernel.is_some() == kernel
                && catalog.unsupported(&selected).is_none()
                && catalog.service_enabled(
                    selected.services_profile,
                    RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
                    Hash::new(RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1).into(),
                )?,
            "wrong Parliament, C10 or lifecycle selection"
        );
        for table in [
            "world.c10_contract_manifests",
            "world.c10_contract_profiles",
            "world.c10_triggers",
        ] {
            ensure!(
                selected
                    .installed_storage
                    .contains(&catalog.world_storage[table])
                    == c10,
                "wrong selection for {table}"
            );
        }
    }
    Ok(())
}

/// Take one addition or migration step through its own Parliament decision and activate it.
pub(super) fn enact(
    f: &Fixture,
    policy: &policy::CampaignPolicy,
    parliament: &ChangeSetV1,
    previous: &ChangeSetV1,
    module: &str,
    step: Option<&str>,
) -> Result<ChangeSetV1> {
    let network = &f.network;
    let head = tip(&network.client())?;
    governed::await_height_on_every_peer(network, head)?;
    same_certified_block(network, head)?;
    // Cover the next native sortition, individual invitations, registrations,
    // six public quorums, jury, notice and support. Idle windows consume no blocks.
    let height = policy
        .slot(head)?
        .checked_add(160)
        .ok_or_else(|| eyre!("upgrade height overflow"))?;
    let draft = governed::draft_step_on_every_validator(
        network,
        module,
        step,
        height,
        bootstrap::file_digest(&f.source_manifest)?,
    )?;
    for peer in network.validators() {
        ensure!(
            tip(&peer.client())? == head
                && selection(peer)?.id()? == previous.successor
                && draft.change_set.predecessor == previous.successor
                && draft.change_set.predecessor != draft.change_set.successor,
            "stale or unchanged upgrade draft"
        );
    }
    let name = step.unwrap_or(module);
    eprintln!(
        "N14_DRAFT step={name} height={head} effective={height} id={}",
        draft.id
    );
    let change = decision::enact_upgrade(f, policy, parliament, draft.change_set)
        .wrap_err_with(|| format!("Parliament decision for {name}"))?;
    let schedule = record(&network.peers()[0], &draft.id.to_string())?
        .ok_or_else(|| eyre!("missing enacted schedule"))?;
    eprintln!(
        "N14_ENACTED step={name} height={} validators=4 findings=6 aye=3 nay=0",
        schedule.approved_height
    );
    // The strict replay starts from the first schedule Parliament approved.
    if previous.id()? == parliament.id()? {
        settlement::preserve_g3(f, &change, schedule.approved_height)?;
        eprintln!("N14_RESTART scheduled={name} validators=4");
    }
    settlement::attest_and_activate(f, &change)?;
    let block = decision::certified_cut(f, height)?;
    eprintln!(
        "N14_ACTIVATED step={name} height={height} support=4 selection={} block={} result={} world={}",
        change.successor,
        block.header().hash(),
        hex::encode(block.result().0),
        hex::encode(block.execution().world_state_root.payload())
    );
    Ok(change)
}

#[test]
#[ignore = "requires the isolated Parliament campaign daemon pair, four peers and five real voting windows"]
fn four_validators_enact_c10_and_migrate_stock_then_replay() -> Result<()> {
    let f = super::campaign::<{ super::CITIZENS }>(8, super::CampaignCut::CandidateKeyed)?;
    eprintln!("N14_PREDECESSOR keyed=true validators=4");
    let parliament = bootstrap::activate(&f)?;
    check_selected(&f, false, false)?;
    eprintln!(
        "N14_G3 release_refused=true support=4 height={} selection={}",
        parliament.effective_height, parliament.successor
    );
    let policy = policy::upgrade_policy()?;
    policy::commit(&f, &policy)?;
    let c10 = enact(&f, &policy, &parliament, &parliament, C10, None)?;
    check_selected(&f, true, false)?;
    let kernel = enact(&f, &policy, &parliament, &c10, LIFECYCLE, None)?;
    check_selected(&f, true, true)?;
    let sample = stock::seed(&f)?;
    let migrate = |previous, step| {
        enact(
            &f,
            &policy,
            &parliament,
            previous,
            stock_replay::MIGRATION,
            Some(step),
        )
    };
    let start = migrate(&kernel, "start")?;
    settlement::restart_staging(&f)?;
    sample.verify_start(&f, &start)?;
    let cut = migrate(&start, "cut_over")?;
    sample.verify_cutover(&f, &cut)?;
    let retire = migrate(&cut, "retire")?;
    sample.verify_retire(&f, &retire)?;
    settlement::replay_upgrades(&f)?;
    sample.verify_retire(&f, &retire)?;
    check_selected(&f, true, true)?;
    for peer in f.network.validators() {
        for change in [&parliament, &c10, &kernel, &start, &cut, &retire] {
            let row = record(peer, &change.id()?.to_string())?
                .ok_or_else(|| eyre!("lost governed change set across restart"))?;
            ensure!(
                row.change_set == *change
                    && row.status == ChangeSetStatusV1::Activated(change.effective_height)
                    && row.attestations.len() == 4,
                "changed approval or activation across restart"
            );
        }
    }
    eprintln!(
        "N14_REPLAY copies=4 restarted=4 height={} selection={}",
        retire.effective_height, retire.successor
    );
    f.runtime.block_on(f.network.shutdown());
    Ok(())
}
