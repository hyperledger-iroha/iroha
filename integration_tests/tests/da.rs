//! Aggregated DA integration tests.
#[path = "da/admission.rs"]
pub(super) mod admission;
#[path = "da/pdp_potr_simulation.rs"]
mod pdp_potr_simulation;
#[path = "da/replication_policy.rs"]
mod replication_policy;

use std::collections::BTreeSet;

use eyre::{Result, ensure};
use iroha_config::parameters::defaults::torii;
use iroha_data_model::{isi::SetParameter, parameter::Parameter, transaction::FeePaymentIntent};
use iroha_test_network::{Network, read_on_dedicated_thread};

/// Install a single producer/epoch scope through an ordinary authorized transaction.
pub(super) async fn install(network: &Network, epoch: u64) -> Result<()> {
    // Config layers are shared. Leave DA paths relative to each daemon's working
    // directory so each Torii retains its own journal writer and receipt spool.
    let mut stores = BTreeSet::new();
    for peer in network.peers() {
        let root = network.env_dir().join(peer.mnemonic());
        let replay = root.join(torii::da_replay_cache_store_dir());
        let journal = replay.join("replay_cursors.journal");
        ensure!(
            journal.symlink_metadata()?.is_file(),
            "expected the peer's replay journal at {}",
            journal.display(),
        );
        for store in [replay, root.join(torii::da_manifest_store_dir())] {
            ensure!(
                store.symlink_metadata()?.is_dir() && stores.insert(store.canonicalize()?),
                "DA store must be a distinct peer directory at {}",
                store.display(),
            );
        }
    }
    let client = network.client();
    // The synchronous SDK must run on a thread with no inherited Tokio runtime.
    let height = read_on_dedicated_thread(move || {
        let status = client.client().get_lane_lifecycle_status()?;
        let policy = admission::policy_for(status, client.client().account().clone(), epoch)?;
        client.submit(
            SetParameter::new(Parameter::Custom(policy.into_custom_parameter())),
            FeePaymentIntent::authority(Vec::new(), None),
        )?;
        Ok(client.client().get_sumeragi_status()?.committed_height)
    })
    .await?;
    network.ensure_blocks(height).await?;
    Ok(())
}
