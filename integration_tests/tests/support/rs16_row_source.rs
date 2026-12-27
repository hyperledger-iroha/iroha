//! An isolated test-network peer serving selected original RS16 rows to one observer.

#[path = "peer_transport_config.rs"]
mod peer_transport_config;

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, ensure, eyre};
use iroha_core::{
    IrohaNetwork,
    sumeragi::{
        certified_chain::CertifiedBlock,
        crypto::{BlsCrypto, core_key},
        driver::traits::{Frame, Net, SendOutcome},
        net::P2pNet,
    },
};
use iroha_data_model::sumeragi_finality::ScheduledSlot;
use iroha_futures::supervisor::{ShutdownSignal, Supervisor};
use iroha_p2p::{
    P2pIdentityKeys,
    network::message::{UpdatePeers, UpdateTopology},
};
use iroha_primitives::erasure::rs16::compact::CompactShape;
use iroha_sumeragi::{
    availability::{AvailabilityFrame, RowBytes, verify_availability},
    message::{PayloadChunk, PayloadManifest, Qc, WireMessage},
    types::{Hash32, PublicKey},
};
use iroha_test_network::{Network, NetworkPeer};
use tokio::{task::JoinHandle, time::timeout_at};

/// A verified non-genesis receipt supplies the original table and canonical proposal bytes.
pub(super) struct Rows {
    pub(super) hash: Hash32,
    pub(super) k: usize,
    pub(super) width: usize,
    pub(super) stripes: usize,
    pub(super) shape: CompactShape,
    codeword: Vec<u8>,
    qc: Qc,
    manifest: PayloadManifest,
}

impl Rows {
    pub(super) fn from_certified(
        parent: &CertifiedBlock,
        certified: &CertifiedBlock,
    ) -> Result<Self> {
        let committed = certified.committed();
        let header = committed
            .header()
            .ok_or_else(|| eyre!("missing certified header"))?;
        let qc = certified
            .commit_qc()
            .ok_or_else(|| eyre!("missing CommitQC"))?;
        let certificate = certified
            .certificate()
            .ok_or_else(|| eyre!("missing original certificate"))?;
        let availability: AvailabilityFrame = norito::decode_canonical(certificate.availability())?;
        let parent = parent.committed();
        let ScheduledSlot::Ready(scheduled) = &parent.commitment().schedule.next else {
            return Err(eyre!("parent did not authorize its successor"));
        };
        ensure!(
            parent.height().checked_add(1) == Some(header.height)
                && scheduled.height == header.height
                && header.parent_hash == parent.core_hash()
                && header.parent_result == parent.result(),
            "source and target do not form a certified parent and child"
        );
        let config = scheduled.height_config()?;
        let crypto = BlsCrypto::new();
        for member in &scheduled.epoch.committee {
            crypto.admit(member.validator.public_key(), &member.proof_of_possession)?;
        }
        let original = verify_availability(
            header.instance,
            &config,
            header,
            availability.as_slice(),
            &crypto,
        )
        .map_err(|error| eyre!("original signature table failed verification: {error:?}"))?;
        ensure!(
            original.block_hash() == qc.block_hash
                && original.block_hash() == committed.core_hash(),
            "source CommitQC differs from original signed header"
        );
        let shape = original.shape();
        let layout = config.epoch.da_layout;
        let mut payload = Vec::with_capacity(shape.payload_bytes());
        committed
            .block()
            .write_resultless_proposal_wire(&mut payload)?;
        let mut codeword = vec![0; shape.encoded_bytes()];
        original
            .verify_payload(
                &payload,
                &mut codeword,
                &mut vec![0; shape.workspace_words()],
                &crypto,
            )
            .map_err(|error| eyre!("certified payload or regenerated row differs from the original table: {error:?}"))?;
        Ok(Self {
            hash: committed.core_hash(),
            k: layout.data_shards as usize,
            width: usize::from(layout.data_shards) + usize::from(layout.parity_shards),
            stripes: shape.stripe_count(),
            codeword,
            qc: qc.clone(),
            manifest: PayloadManifest {
                header: header.clone(),
                availability,
            },
            shape,
        })
    }

    /// Exactly k rows on every previous stripe and k−1 on the terminal stripe.
    pub(super) fn prefix_indices(&self) -> Vec<u32> {
        (0..self.stripes)
            .flat_map(|stripe| {
                let count = self.k - usize::from(stripe + 1 == self.stripes);
                (0..count).map(move |row| (stripe * self.width + row) as u32)
            })
            .collect()
    }

    /// Release the first parity row; the final data coordinate never traverses the socket.
    pub(super) fn final_index(&self) -> u32 {
        ((self.stripes - 1) * self.width + self.k) as u32
    }

    fn chunk(&self, index: u32) -> Result<PayloadChunk> {
        let range = self
            .shape
            .chunk_range(index as usize)
            .ok_or_else(|| eyre!("row outside signed shape"))?;
        Ok(PayloadChunk {
            instance: self.manifest.header.instance,
            height: self.qc.height,
            block_hash: self.hash,
            index,
            bytes: RowBytes::from_untrusted(self.codeword[range].to_vec())?,
        })
    }
}

/// A harness-owned validator transport is started only after its daemon has stopped.
pub(super) struct Source {
    net: P2pNet<IrohaNetwork>,
    observer: PublicKey,
    instance: Hash32,
    shutdown: ShutdownSignal,
    task: Option<JoinHandle<iroha_futures::supervisor::Result<()>>>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.shutdown.send();
    }
}

impl Source {
    pub(super) async fn connect(
        network: &Network,
        stopped: &NetworkPeer,
        observer: &NetworkPeer,
        deadline: Instant,
    ) -> Result<Self> {
        ensure!(
            network.validators().iter().any(|p| p.id() == stopped.id())
                && network.observers().iter().any(|p| p.id() == observer.id())
                && stopped.process_id().await.is_none()
                && observer.process_id().await.is_some(),
            "row source requires a stopped test validator and a running test observer"
        );
        let local = peer_transport_config::stopped_process_config(stopped)?;
        let genesis = network.genesis();
        ensure!(
            local.common.peer.id() == &stopped.id()
                && local.genesis.expected_hash == genesis.0.hash()
                && local
                    .common
                    .trusted_peers
                    .value()
                    .others
                    .iter()
                    .any(|peer| peer.id() == &observer.id()),
            "stopped validator run has a different identity, genesis or trusted observer"
        );
        let capabilities = peer_transport_config::handshake_capabilities(&local, &genesis.0)?;
        let instance = Hash32(
            capabilities
                .consensus
                .as_ref()
                .ok_or_else(|| eyre!("missing consensus handshake"))?
                .consensus_fingerprint,
        );
        let keys = P2pIdentityKeys::new(
            local.common.key_pair,
            local.common.soranet_transport_key_pair,
        )?;
        let mut supervisor = Supervisor::new();
        let shutdown = supervisor.shutdown_signal();
        let trusted = HashSet::from([observer.id()]);
        let (actor, child) = timeout_at(
            deadline.into(),
            IrohaNetwork::start_with_crypto_and_initial_authorities(
                keys,
                local.network,
                network.network_id(),
                capabilities,
                trusted.clone(),
                HashSet::new(),
                None,
                shutdown.clone(),
            ),
        )
        .await
        .wrap_err("starting row source exceeded test deadline")??;
        supervisor.monitor(child);
        let remote_key = core_key(observer.public_key())?;
        let mut online = actor.online_peers_receiver();
        actor.update_topology(UpdateTopology(trusted));
        actor.update_peers_addresses(UpdatePeers(vec![(observer.id(), observer.p2p_address())]));
        let source = Self {
            net: P2pNet::new(actor),
            instance,
            observer: remote_key,
            shutdown,
            task: Some(tokio::spawn(supervisor.start())),
        };
        timeout_at(
            deadline.into(),
            online.wait_for(|peers| peers.iter().any(|peer| peer.id() == &observer.id())),
        )
        .await
        .wrap_err("observer did not authenticate the isolated row source")??;
        Ok(source)
    }

    async fn send(&self, message: WireMessage, deadline: Instant) -> Result<()> {
        ensure!(
            message.instance() == &self.instance,
            "source and target instance mismatch"
        );
        let frame = Frame {
            instance: self.instance,
            class: message.traffic_class(),
            bytes: Arc::from(message.encode()?),
        };
        timeout_at(deadline.into(), async {
            let mut admission = self.net.send(&self.observer, &frame);
            loop {
                match admission {
                    SendOutcome::Admitted => return Ok(()),
                    SendOutcome::Closed | SendOutcome::Rejected => {
                        return Err(eyre!("row source P2P frame refused"));
                    }
                    SendOutcome::Backpressured(pending) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        admission = pending.retry();
                    }
                }
            }
        })
        .await
        .wrap_err("row source P2P admission exceeded deadline")?
    }

    pub(super) async fn send_metadata(&self, rows: &Rows, deadline: Instant) -> Result<()> {
        self.send(WireMessage::Qc(rows.qc.clone()), deadline)
            .await?;
        self.send(
            WireMessage::PayloadManifest(rows.manifest.clone()),
            deadline,
        )
        .await
    }

    pub(super) async fn send_row(&self, rows: &Rows, index: u32, deadline: Instant) -> Result<()> {
        self.send(WireMessage::PayloadChunk(rows.chunk(index)?), deadline)
            .await
    }

    pub(super) async fn shutdown(mut self) -> Result<()> {
        self.shutdown.send();
        self.task
            .take()
            .expect("source owns its supervisor")
            .await?
            .map_err(|e| eyre!("{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core::{state::AllocationBudget, sumeragi::certified_chain::CertifiedPrefix};
    use iroha_data_model::{
        NetworkId,
        block::{SharedSignedBlock, decode_framed_signed_block},
    };
    use iroha_model_base::chain::ChainId;

    #[test]
    fn captured_signed_basis_requires_the_last_parity_row() -> Result<()> {
        iroha_genesis::init_instruction_registry();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures/core/first_release_history");
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let block = |height| -> Result<SharedSignedBlock> {
            let bytes = std::fs::read(root.join(format!("block-{height}.wire")))?;
            Ok(
                SharedSignedBlock::try_new(decode_framed_signed_block(&bytes)?, &budget)
                    .map_err(|(_, error)| error)?,
            )
        };
        let genesis = block(1)?;
        let mut prefix = CertifiedPrefix::new(
            &ChainId::from("sumeragi-node-test"),
            NetworkId::from_genesis_hash(genesis.hash()),
            genesis,
        )?;
        let parent = prefix.push(block(2)?)?.into_parts().0;
        let target = prefix.push(block(3)?)?.into_parts().0;
        let rows = Rows::from_certified(&parent, &target)?;
        assert!(Rows::from_certified(&target, &parent).is_err());
        let basis = rows.prefix_indices();
        let final_row = rows.final_index();
        assert_eq!(basis.len() + 1, rows.k * rows.stripes);
        assert_eq!(final_row as usize % rows.width, rows.k);
        let mut received = vec![None; rows.shape.chunk_count()];
        for index in basis {
            received[index as usize] = Some(rows.chunk(index)?.bytes);
        }
        let mut payload = vec![0; rows.shape.payload_bytes()];
        let mut codeword = vec![0; rows.shape.encoded_bytes()];
        let mut work = vec![0; rows.shape.workspace_words()];
        let mut decode = |received: &[Option<RowBytes>]| {
            let borrowed = received
                .iter()
                .map(|row| row.as_ref().map(RowBytes::as_slice))
                .collect::<Vec<_>>();
            rows.shape.reconstruct_into(
                &borrowed,
                &mut payload,
                &mut codeword,
                &mut work,
                |index, bytes| {
                    rows.shape
                        .chunk_range(index)
                        .is_some_and(|r| &rows.codeword[r] == bytes)
                },
            )
        };
        assert!(decode(&received).is_err());
        assert!(received[final_row as usize].is_none());
        received[final_row as usize] = Some(rows.chunk(final_row)?.bytes);
        assert!(decode(&received).is_ok());
        let mut original = Vec::new();
        target
            .committed()
            .block()
            .write_resultless_proposal_wire(&mut original)?;
        assert_eq!(payload, original);
        Ok(())
    }
}
