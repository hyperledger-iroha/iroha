//! Authenticate the ledger clock from signed genesis and a contiguous Global history.

use std::{
    num::NonZeroU64,
    sync::{Arc, Mutex},
};

use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier, VerifiedSumeragiBlock},
};
use iroha_model_base::peer::PeerId;

use super::{Client, NetworkId, Result, ensure, eyre, read_on_dedicated_thread, sandbox};

/// One verifier follows the uninterrupted peer through both restarts of the fourth seat.
pub(super) struct LedgerClock {
    client: Client,
    node: PeerId,
    history: Arc<Mutex<SumeragiFinalityVerifier>>,
}

impl LedgerClock {
    pub(super) fn new(network: &sandbox::SerializedNetwork, client: &Client) -> Result<Self> {
        let bundle = network.native_genesis_provisioning_bundle()?;
        let manifest = norito::json::from_slice(&bundle.manifest_json)?;
        let genesis = iroha_genesis::validate_prepared_genesis_bundle(
            &bundle.signed_wire,
            &manifest,
            &bundle.public_key,
            bundle.block_hash,
        )?;
        ensure!(
            NetworkId::from_genesis_hash(genesis.expected_hash()) == *client.client().network_id()
                && genesis.consensus_metadata().sumeragi_context.root_scope
                    == SumeragiRootScope::Global
                && genesis.validator_pops().len() == network.peers().len()
                && genesis.validator_pops().iter().all(|(key, _)| network
                    .peers()
                    .iter()
                    .any(|peer| peer.id().public_key() == key)),
            "clock genesis differs from the provisioned Global network"
        );
        let validators = genesis
            .validator_pops()
            .iter()
            .map(|(key, pop)| FinalityValidator {
                public_key: key.clone(),
                proof_of_possession: pop.clone(),
            })
            .collect();
        let verifier = SumeragiFinalityVerifier::new(
            genesis.block(),
            network.chain_id().as_ref(),
            validators,
        )?;
        Ok(Self {
            client: client.clone(),
            node: network.peers()[0].id(),
            history: Arc::new(Mutex::new(verifier)),
        })
    }

    /// A fresh node signature locates the tip. Authenticate every missed parent
    /// and the tip itself against the original committee before reading its time.
    pub(super) async fn tip(&self) -> Result<VerifiedSumeragiBlock> {
        let client = self.client.clone();
        let node = self.node.clone();
        let history = Arc::clone(&self.history);
        read_on_dedicated_thread(move || {
            let reader = client.client();
            let signed = reader
                .get_latest_sumeragi_finality_attestation(
                    rand::random(),
                    &node,
                    SumeragiRootScope::Global,
                )?
                .into_attestation();
            let mut verifier = history
                .lock()
                .map_err(|_| eyre!("Kaigi finality verifier poisoned"))?;
            if verifier.authenticated_height().is_none() {
                verifier.verify(&signed.body.genesis_finality_proof)?;
            }
            let proof = signed.body.finality_proof;
            let previous = verifier
                .authenticated_height()
                .ok_or_else(|| eyre!("missing genesis decision"))?;
            ensure!(
                proof.height() >= previous && proof.height() > 1,
                "Kaigi tip regressed or has no committed work"
            );
            for height in previous.saturating_add(1)..proof.height() {
                let parent = reader.get_sumeragi_finality_proof(
                    NonZeroU64::new(height).expect("positive height"),
                    SumeragiRootScope::Global,
                )?;
                verifier.verify(&parent)?;
                verifier.retain_recent_decisions(3);
            }
            let block = if proof.height() == previous {
                verifier.verify_retained_decision(&proof)?
            } else {
                verifier.verify(&proof)?
            };
            block.verify_global_scope(*reader.network_id(), verifier.chain_id())?;
            verifier.retain_recent_decisions(3);
            Ok(block)
        })
        .await
    }

    pub(super) async fn now(&self) -> Result<u64> {
        Ok(self.tip().await?.header().creation_time_ms)
    }
}
