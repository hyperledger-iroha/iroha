//! F40 release soak on independent daemon stores, under the native entry and byte bounds.

#[path = "full_capacity/partition.rs"]
mod partition;

use super::{
    portable_recovery::{anchored_prefix, proof, verify_commit},
    *,
};
use iroha_core::sumeragi::test_chain::f40::{FRESH_SLOTS, Inventory, Source, prefix::populate};
use iroha_data_model::transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder};
use iroha_sumeragi::safety::{RecordState, read_record};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
use partition::Partition;
use std::{borrow::Cow, collections::BTreeSet, path::PathBuf};

fn validator_key(peer: &NetworkPeer) -> Result<&iroha_crypto::KeyPair> {
    peer.bls_key_pair()
        .filter(|key| key.public_key() == peer.public_key())
        .ok_or_else(|| eyre!("missing installed validator key for {}", peer.id()))
}

struct Stores {
    records: PathBuf,
    log: PathBuf,
    bodies: PathBuf,
}

impl Stores {
    fn for_peer(peer: &NetworkPeer) -> Result<Self> {
        let (config, _) = peer
            .latest_start_config()
            .ok_or_else(|| eyre!("no daemon config"))?;
        let dir = config.parent().ok_or_else(|| eyre!("no peer directory"))?;
        let kura = peer.kura_store_dir();
        let mut name = kura
            .file_name()
            .ok_or_else(|| eyre!("no Kura directory"))?
            .to_owned();
        name.push("-sumeragi-bodies");
        Ok(Self {
            records: dir.join("consensus-records"),
            log: dir.join("installation.log"),
            bodies: kura.with_file_name(name),
        })
    }
}

fn registration(network: &Network) -> Result<(AccountId, SignedTransaction)> {
    let (account, _) = gen_account_in("wonderland");
    let mut builder = TransactionBuilder::new(
        NetworkId::from_genesis_hash(network.genesis().0.hash()),
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Register::account(Account::new(account.clone()))]);
    builder.set_ttl(Duration::from_secs(3600));
    Ok((account, builder.try_sign(ALICE_KEYPAIR.private_key())?))
}

fn restart(network: &Network, rt: &Runtime, routes: &Partition) -> Result<()> {
    for peer in network.validators() {
        let mut layers: Vec<_> = network.config_layers_for_peer(peer).collect();
        layers.push(Cow::Owned(routes.layer(peer)));
        rt.block_on(async {
            tokio::time::timeout(
                network.peer_startup_timeout(),
                peer.start_checked(layers.iter(), None),
            )
            .await
        })
        .map_err(|_| eyre!("F40 restart timed out on {}", peer.id()))??;
    }
    Ok(())
}

fn isolated(network: &Network, rt: &Runtime, expected_view: u64) -> Result<()> {
    for peer in network.validators() {
        let status = peer.client().client().get_sumeragi_status()?;
        ensure!(
            rt.block_on(peer.status())?.peers == 0,
            "partition leaked a P2P connection"
        );
        ensure!(
            status.is_signing()
                && status.signer.as_ref() == Some(peer.public_key())
                && status.committed_height == 1
                && status.applied_height == 1
                && status.height == 2
                && status.high_qc_view.is_none()
                && status.view == expected_view,
            "unexpected isolated status on {}: {status:?}",
            peer.id()
        );
    }
    Ok(())
}

/// A disappearance after application could be ordinary block pruning. Check the native
/// files first, then read the same daemon's monotone applied cursor.
fn observe_release(network: &Network, inventories: &[Inventory], deadline: Instant) -> Result<()> {
    let mut released = BTreeSet::new();
    loop {
        for (seat, (peer, inventory)) in network.validators().iter().zip(inventories).enumerate() {
            if released.contains(&seat) {
                continue;
            }
            for path in &inventory.probes {
                if !path.try_exists()? {
                    let status = peer.client().client().get_sumeragi_status()?;
                    if status.applied_height == 1 {
                        eprintln!(
                            "F40 released original custody before apply on seat {seat} at view {}",
                            status.view
                        );
                        released.insert(seat);
                    }
                    break;
                }
            }
        }
        if released.len() >= 3 {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "missing pre-apply release quorum: {released:?}, {:?}",
            statuses(network)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn four_full_validators_heal_and_restart() -> Result<()> {
    init_instruction_registry();
    let builder = builder().with_config_layer(|layer| {
        layer
            .write(["sumeragi", "records_dir"], "consensus-records")
            .write(["sumeragi", "installation_log"], "installation.log");
    });
    let started = sandbox::start_network_blocking_or_skip(
        builder,
        stringify!(four_full_validators_heal_and_restart),
    )?;
    with_validators(started, [3; 4], |network, rt| {
        let peers = network.validators();
        wait_for_committed(network, 1, network.sync_timeout(), &[])?;
        let mut prefixes = peers
            .iter()
            .map(|p| anchored_prefix(network, p, 1))
            .collect::<Result<Vec<_>>>()?;
        let genesis = proof(&peers[0], 1, prefixes[0].root_scope())?;
        let chain_id = network.chain_id();
        let source = Source::from_genesis(&genesis, chain_id.as_ref())?;
        let stores = peers
            .iter()
            .map(Stores::for_peer)
            .collect::<Result<Vec<_>>>()?;
        for (peer, prefix) in peers.iter().zip(&prefixes) {
            let frame = proof(peer, 1, prefix.root_scope())?;
            let other = Source::from_genesis(&frame, chain_id.as_ref())?;
            ensure!(
                other.genesis_result == source.genesis_result && other.instance == source.instance,
                "different executed genesis on {}",
                peer.id()
            );
        }
        // A completed idle timeout ensures every key has a real installed signing record.
        let deadline = Instant::now() + network.sync_timeout();
        while !statuses(network)
            .into_iter()
            .all(|s| s.is_ok_and(|s| s.view > 0 && s.is_signing()))
        {
            ensure!(Instant::now() < deadline, "no initial timeout quorum");
            std::thread::sleep(Duration::from_millis(200));
        }
        rt.block_on(network.shutdown());
        let devices = peers
            .iter()
            .zip(&stores)
            .map(|(peer, dirs)| {
                ensure!(!peer.is_running(), "validator is still running");
                source.open_peer(&dirs.records, &dirs.log, &dirs.bodies, validator_key(peer)?)
            })
            .collect::<Result<Vec<_>>>()?;

        let signing_records: Vec<_> = devices
            .iter()
            .map(|device| {
                let path = device.records.record_path(&source.instance, &device.key);
                (device.key.clone(), path)
            })
            .collect();
        let (_, input) = registration(network)?;
        let inventories = std::thread::scope(|scope| -> Result<_> {
            std::thread::Builder::new()
                .name("f40-prefix".into())
                .stack_size(32 * 1024 * 1024)
                .spawn_scoped(scope, || populate(&source, &genesis, devices, input))?
                .join()
                .map_err(|_| eyre!("prefix worker panicked"))?
        })?;
        let mut all = BTreeSet::new();
        let mut view = 0;
        for ((inventory, dirs), peer) in inventories.iter().zip(&stores).zip(peers) {
            ensure!(
                inventory.height == 2
                    && inventory.originals.is_empty()
                    && inventory.hashes.len() == FRESH_SLOTS
                    && inventory.hashes.iter().all(|&hash| all.insert(hash)),
                "incomplete or shared proposal custody"
            );
            let record = source.read_record(&dirs.records, &dirs.log, validator_key(peer)?)?;
            ensure!(
                record.prepare.is_none()
                    && record.lock.is_none()
                    && record.proposal_signature.is_some()
                    && inventory.signing_ceiling.is_some()
                    && record.timeout_view() == Some(record.resume_view()),
                "unexpected signing state at handoff"
            );
            view = view.max(record.resume_view());
            eprintln!(
                "F40 {} entries={} bytes={} ceiling={:?} view={}",
                peer.id(),
                inventory.hashes.len(),
                inventory.bytes,
                inventory.signing_ceiling,
                record.resume_view()
            );
        }
        ensure!(all.len() == 4 * FRESH_SLOTS, "missing independent custody");
        let mut routes = {
            let _entered = rt.enter();
            Partition::new(network)?
        };
        restart(network, rt, &routes)?;
        isolated(network, rt, view)?;
        // Queue identical fresh work at every seat during isolation. After this point
        // transport healing is the only input until all four peers apply the first block.
        let (first, tx) = registration(network)?;
        for peer in peers {
            peer.client().submit_transaction(&tx)?;
        }
        for _ in 0..6 {
            std::thread::sleep(Duration::from_secs(1));
            isolated(network, rt, view)?;
        }
        for store in &inventories {
            let dir = store
                .probes
                .first()
                .and_then(|p| p.parent())
                .ok_or_else(|| eyre!("no original file probes"))?;
            ensure!(
                std::fs::read_dir(dir)?
                    .collect::<std::io::Result<Vec<_>>>()?
                    .len()
                    == FRESH_SLOTS
                    && store.probes.iter().all(|path| path.is_file()),
                "custody changed during isolation"
            );
        }
        eprintln!("F40 partition held at H2 view {view} on four full stores");
        let heal = Instant::now();
        let deadline = heal + Duration::from_secs(600);
        routes.heal()?;
        observe_release(network, &inventories, deadline)?;
        wait_for_progress(
            network,
            2,
            deadline.saturating_duration_since(Instant::now()),
            &[],
            sumeragi_statuses_applied_through_commit,
        )?;
        let mut accounts = vec![first];
        let first = verify_commit(network, &mut prefixes, 2, &accounts)?;
        let qc = first
            .commit_qc()
            .ok_or_else(|| eyre!("missing first CommitQC"))?;
        ensure!(
            qc.view >= view + 4 && !all.contains(&qc.block_hash),
            "no full rotation under pressure or reused a stranded proposal"
        );
        eprintln!(
            "F40 healed and applied at view {} after {:?}, exact signers={}",
            qc.view,
            heal.elapsed(),
            qc.signers.count_ones()
        );
        let mut signers = 0;
        for at in [3, 4] {
            accounts.push(register_account_everywhere(network, &[])?);
            signers = verify_commit(network, &mut prefixes, at, &accounts)?
                .commit_qc()
                .ok_or_else(|| eyre!("missing CommitQC at height {at}"))?
                .signers
                .count_ones();
        }
        // The standby validator can apply H4 without voting. Leave the daemons
        // running for an idle timeout if necessary so every seat has persisted
        // a signature at H4 or later. Read the atomically published records here
        // and still verify each installation and its final record after shutdown.
        let deadline = Instant::now() + network.sync_timeout();
        for ((key, path), peer) in signing_records.iter().zip(peers) {
            loop {
                let state = RecordState::Present(std::fs::read(path)?);
                let record = read_record(&*source.crypto, &source.instance, key, &state)?
                    .ok_or_else(|| eyre!("missing signing record on {}", peer.id()))?;
                if record.height >= 4 {
                    break;
                }
                ensure!(
                    Instant::now() < deadline,
                    "signing history stalled at height {} on {} after H4",
                    record.height,
                    peer.id()
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        rt.block_on(network.shutdown());
        // A validator writes its record only to sign. The quorum certifies H4 without waiting
        // for the remaining seat, whose last record may still describe an earlier height.
        let mut advanced = 0;
        for (peer, dirs) in peers.iter().zip(&stores) {
            ensure!(
                source
                    .stored(&dirs.bodies)?
                    .iter()
                    .all(|&(h, hash, _)| h > 2 && !all.contains(&hash)),
                "stranded custody survived application on {}",
                peer.id()
            );
            let record = source.read_record(&dirs.records, &dirs.log, validator_key(peer)?)?;
            ensure!(
                record.height >= 2,
                "signing history was lost on {}",
                peer.id()
            );
            advanced += usize::from(record.height >= 4);
        }
        ensure!(
            advanced >= signers,
            "{signers} validators signed H4, but only {advanced} signing records reached it"
        );
        restart(network, rt, &routes)?;
        wait_for_committed(network, 4, network.sync_timeout(), &[])?;
        accounts.push(register_account_everywhere(network, &[])?);
        verify_commit(network, &mut prefixes, 5, &accounts)?;
        for status in statuses(network) {
            ensure!(status?.is_signing(), "validator lost its signing identity");
        }
        eprintln!(
            "F40 verified agreement through H5, pruning, cold restart and four signing seats"
        );
        Ok(())
    })
}
