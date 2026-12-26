//! Test-only daemon for the disposable four-peer Stock integration gate.
//!
//! Build this example with `VERGEN_GIT_SHA=local-fast-build` and no sealed
//! release marker. Each daemon retains private random finality and witness
//! keys across restarts. Never install this
//! executable or these keys on a deployed network.

#[path = "stock_pq_validator/keys.rs"]
mod keys;
#[path = "stock_pq_validator/genesis.rs"]
mod stock_genesis;
#[path = "stock_pq_validator/witness.rs"]
mod witness;

use std::{
    io,
    sync::mpsc,
    time::{Duration, Instant},
};

use iroha_core::sumeragi::{
    finality::pq::{
        PqFinalitySignerV1, archive::PqFinalityArchiveV1, publisher::PqFinalityPublisherV1,
        service::RecoveredGenesisV1,
    },
    node::NodeIdentity,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::decode_framed_signed_block,
    sumeragi_finality::{
        MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof, authenticated_genesis,
        pq::SumeragiPqVerifierV1,
    },
};
use iroha_fs::{OwnerDirectory, PrivateDirectory};
use iroha_wallet::stock::StockFinalityPolicyV1;

const SEATS: usize = 4;
const TEST_CHAIN: &str = "00000000-0000-0000-0000-000000000000";
const START_LIMIT: usize =
    StockFinalityPolicyV1::MAX_POLICY_BYTES + MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;

fn refused(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

// The harness can obtain the original height-one execution only after the
// native validators start. Wait outside consensus and only after recovery.
fn commission(
    recovered: &RecoveredGenesisV1,
    identity: &NodeIdentity,
    stop: mpsc::Receiver<()>,
    done: mpsc::Sender<()>,
) -> io::Result<PqFinalityArchiveV1> {
    let network = recovered.network;
    let cwd = std::env::current_dir()?;
    let environment = OwnerDirectory::open(
        cwd.parent()
            .ok_or_else(|| refused("missing test network directory"))?,
    )?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let root = loop {
        if let Some(root) = environment.open_private_child_optional("stock-pq")? {
            break root;
        }
        pause(deadline, &stop)?;
    };
    let keys::Enrollment {
        signer,
        finality,
        witness: witness_key,
    } = keys::provision(&OwnerDirectory::open(&cwd)?, &root, network, identity)?;
    let (policy, proof): (StockFinalityPolicyV1, SumeragiFinalityProof) = loop {
        if let Some(bytes) = root.read_optional("start.norito", START_LIMIT)? {
            break norito::decode_canonical_with_limits(
                &bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
            .map_err(|_| refused("invalid Stock test startup frame"))?;
        }
        pause(deadline, &stop)?;
    };
    if policy.network != network
        || policy.chain != TEST_CHAIN
        || policy.chain != recovered.chain
        || policy.initial.len() != SEATS
        || policy.initial_keys.len() != SEATS
        || proof.height() != 1
        || proof.committee != policy.initial
    {
        return Err(refused("unexpected Stock test network or committee"));
    }
    let genesis = decode_framed_signed_block(&policy.genesis)
        .map_err(|_| refused("invalid Stock test genesis frame"))?;
    let (epoch, _) = authenticated_genesis(&genesis)
        .map_err(|_| refused("invalid Stock test genesis signature or epoch"))?
        .into_parts();
    let expected = AccountId::new(stock_genesis::authority().public_key().clone());
    if !epoch.mode.is_permissioned()
        || epoch.network_id != network
        || epoch.committee.len() != SEATS
        || !genesis
            .external_transactions()
            .next()
            .is_some_and(|transaction| transaction.authority() == &expected)
    {
        return Err(refused(
            "expected the pinned four-validator ML-DSA test genesis",
        ));
    }
    let slot = epoch
        .committee
        .iter()
        .position(|member| member.validator == identity.node_id)
        .ok_or_else(|| refused("test validator absent from signed genesis"))?;
    let mut verifier = SumeragiPqVerifierV1::new(
        &genesis,
        network,
        &policy.chain,
        policy.initial,
        policy.initial_keys,
    )
    .map_err(|_| refused("invalid Stock test Global trust anchors"))?;
    let mut expected = verifier.clone();
    expected
        .verify_genesis(&proof)
        .map_err(|_| refused("invalid Stock test height-one execution"))?;
    verifier
        .verify_genesis(&recovered.proof)
        .map_err(|_| refused("invalid local height-one execution"))?;
    if verifier.tip_digest() != expected.tip_digest() {
        return Err(refused(
            "Stock test proof differs from local genesis execution",
        ));
    }
    drop(expected);

    if verifier.keys().get(slot) != Some(&finality) {
        return Err(refused("Stock signing key differs from the pinned slot"));
    }
    let publisher = PqFinalityPublisherV1::new(signer, verifier.clone(), Default::default())
        .map_err(|_| refused("Stock test finality publisher refused commissioning"))?;
    if !publisher.matches(network, identity) {
        return Err(refused("Stock signing record belongs to another validator"));
    }

    let mut archives = (0..SEATS)
        .map(|seat| root.open_child(format!("archive-{seat}")))
        .collect::<io::Result<Vec<_>>>()?;
    let mirrors = archives
        .iter()
        .enumerate()
        .filter(|(seat, _)| *seat != slot)
        .map(|(_, directory)| directory.path().to_path_buf())
        .collect::<Vec<_>>();
    let archive = PqFinalityArchiveV1::new(publisher, archives[slot].path(), &mirrors)?;
    for directory in &archives {
        directory.revalidate()?;
    }
    if policy.witnesses.len() != SEATS
        || policy.witnesses[slot].0 != *identity.node_id.public_key()
        || policy.witnesses[slot].1 != *witness_key.public_key()
        || !policy
            .witnesses
            .iter()
            .zip(&proof.committee)
            .all(|((key, _), validator)| *key == validator.public_key)
    {
        return Err(refused("incorrect Stock test witness roster"));
    }
    let trust = iroha_wallet::stock::StockTrustV1::from_pinned_roster(
        network,
        policy.chain,
        policy.schema,
        policy.first..=policy.last,
        policy.witnesses,
    )
    .map_err(|_| refused("invalid Stock test witness trust anchors"))?;
    let worker = witness::Worker {
        key: witness_key,
        slot: u8::try_from(slot).map_err(|_| refused("invalid Stock test witness slot"))?,
        local: archives.swap_remove(slot),
        requests: root.open_child(format!("witness-{slot}"))?,
        verifier,
        trust,
    };
    std::thread::Builder::new()
        .name("stock-test-witness".to_owned())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            if worker.run(stop).is_err() {
                eprintln!("Stock test witness stopped after an invalid or unavailable read");
            }
            let _ = done.send(());
        })?;
    Ok(archive)
}

fn pause(deadline: Instant, stop: &mpsc::Receiver<()>) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Stock test harness did not publish genesis within 120 seconds",
        ));
    }
    match stop.recv_timeout(remaining.min(Duration::from_millis(100))) {
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Stock test daemon stopped",
        )),
    }
}

fn main() {
    let build = iroha_core::compiled_build_metadata!();
    let (shutdown, stop) = mpsc::channel();
    let (done, exited) = mpsc::channel();
    let runtime = PqFinalityArchiveV1::deferred(move |genesis, identity| {
        commission(genesis, identity, stop, done)
    });
    let outcome = irohad::run_with_sumeragi_pq_finality(build, None, runtime);
    drop(shutdown);
    let _ = exited.recv_timeout(Duration::from_millis(250));
    if let Err(report) = outcome {
        eprintln!("{report:?}");
        std::process::exit(1);
    }
}
