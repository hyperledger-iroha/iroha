//! Aggregated DA integration tests.
#[path = "da/admission.rs"]
pub(super) mod admission;
#[path = "da/pdp_potr_simulation.rs"]
mod pdp_potr_simulation;
#[path = "da/replication_policy.rs"]
mod replication_policy;

use eyre::Result;
use iroha_data_model::{isi::SetParameter, parameter::Parameter, transaction::FeePaymentIntent};
use iroha_test_network::{Network, read_on_dedicated_thread};

/// Install a single producer/epoch scope through an ordinary authorized transaction.
pub(super) async fn install(network: &Network, epoch: u64) -> Result<()> {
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
