//! Spartan settlement and four-seat snapshot, restart and successor replay checks.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, ensure, eyre};
use iroha_config_base::read::ConfigReader;
use iroha_core::kura::{BlockIndex, BlockStore, Kura};
use iroha_data_model::{
    isi::kagemusha_wallet::{
        KagemushaWalletLedgerV1,
        spartan::{
            ActivateKagemushaSpartanV1, InstallKagemushaSpartanProgramsV1, UnloadKagemushaSpartanV1,
        },
    },
    runtime::{
        definition::SelectionId,
        lifecycle::{ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1},
    },
    sumeragi_finality::VerifiedSumeragiBlock,
};
use iroha_test_network::NetworkPeer;
use norito::json::{self, Value};

use super::{
    Fixture,
    bootstrap::{self, governed},
    decision, predecessor,
};
use crate::{
    fee, record, same_certified_block, selection, snapshot_heights, tip, unix_ms, wait_until,
};

#[path = "monetary.rs"]
mod monetary;

const G3_SNAPSHOTS: &str = "parliament-g3-snapshots";

/// Validators may retain different valid certificates for the same execution. Bind each
/// stopped copy to its own original frame and all four to the genesis-verified decision.
struct CertifiedCut {
    block: VerifiedSumeragiBlock,
    selection: SelectionId,
    frames: Vec<iroha_crypto::Hash>,
}

impl CertifiedCut {
    fn capture(f: &Fixture) -> Result<Self> {
        let network = &f.network;
        ensure!(network.peers().len() == 4, "expected four fixture seats");
        let height = tip(&network.client())?;
        governed::await_height_on_every_peer(network, height)?;
        let block = decision::certified_cut(f, height)?;
        let selected = selection(&network.peers()[0])?.id()?;
        let mut frames = Vec::with_capacity(4);
        for peer in network.peers() {
            let proof = peer
                .client()
                .client()
                .get_sumeragi_finality_proof(block.header().height(), block.root_scope())?;
            ensure!(
                proof
                    .decode_checked(block.root_scope().into())?
                    .matches_native_execution_decision(
                        &block.header().hash(),
                        block.core_hash().0,
                        block.result().0,
                        block.commitment(),
                    )
                    && selection(peer)?.id()? == selected
                    && tip(&peer.client())? == height,
                "seat disagrees on certified execution, selection or tip at {height}"
            );
            frames.push(iroha_crypto::Hash::new(&proof.block_wire));
        }
        Ok(Self {
            block,
            selection: selected,
            frames,
        })
    }

    fn restart_retained(&self, f: &Fixture) -> Result<()> {
        let network = &f.network;
        f.runtime.block_on(async {
            futures_util::future::try_join_all(network.peers().iter().map(|peer| async move {
                let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
                peer.restart_with_development_daemon(layers.iter(), &f.daemon)
                    .await
            }))
            .await
        })?;
        wait_until(
            "four retained stores restored",
            Duration::from_secs(300),
            || {
                Ok(network.peers().iter().all(|peer| {
                    peer.is_running() && tip(&peer.client()).is_ok_and(|h| h == self.block.height())
                }))
            },
        )?;
        let restored = Self::capture(f)?;
        ensure!(
            restored.block.header().hash() == self.block.header().hash()
                && restored.block.result() == self.block.result()
                && restored.frames == self.frames
                && restored.block.commitment() == self.block.commitment()
                && restored.selection == self.selection,
            "retained stores restored a different tip, commitment or selection"
        );
        Ok(())
    }
}

/// Preserve each stopped seat's authenticated snapshot independently of later periodic saves.
fn save_snapshot(f: &Fixture, boundary: &CertifiedCut) -> Result<()> {
    let network = &f.network;
    let cut = boundary.block.height();
    for peer in network.peers() {
        wait_until(
            "seat saved the certified cut",
            Duration::from_secs(300),
            || Ok(snapshot_heights(peer)?.contains(&cut)),
        )?;
    }
    let root = network.env_dir().join(G3_SNAPSHOTS);
    fs::create_dir(&root)?;
    f.runtime.block_on(network.shutdown());
    for (i, peer) in network.peers().iter().enumerate() {
        let (config, dir) = peer_config(peer)?;
        let parsed = ConfigReader::new()
            .without_env()
            .read_toml_with_extends(&config)
            .map_err(|_| eyre!("unreadable seat configuration"))?
            .read_and_complete::<iroha_config::parameters::user::Root>()
            .map_err(|_| eyre!("incomplete seat configuration"))?
            .parse()
            .map_err(|_| eyre!("invalid seat configuration"))?;
        copy_tree(
            &dir.join(parsed.snapshot.store_dir.resolve_relative_path()),
            &root.join(i.to_string()),
        )?;
    }
    fs::write(root.join("height"), cut.to_string())?;
    boundary.restart_retained(f)
}

/// Stop after the first copy stage. The restored cursor and rows must be
/// observed before another paid transaction can advance staging.
pub(super) fn restart_staging(f: &Fixture) -> Result<()> {
    let cut = CertifiedCut::capture(f)?;
    f.runtime.block_on(f.network.shutdown());
    cut.restart_retained(f)
}

/// Retain the exact approved schedule before any validator signs support.
pub(super) fn preserve_g3(f: &Fixture, change: &ChangeSetV1, approved: u64) -> Result<()> {
    let network = &f.network;
    let boundary = CertifiedCut::capture(f)?;
    let cut = boundary.block.height();
    ensure!(
        cut >= approved && cut < change.effective_height,
        "G3 recovery cut outside schedule"
    );
    save_snapshot(f, &boundary)?;
    let id = change.id()?.to_string();
    for peer in network.peers() {
        wait_until("restored the G3 schedule", Duration::from_secs(300), || {
            Ok(tip(&peer.client()).is_ok_and(|h| h == cut)
                && record(peer, &id).is_ok_and(|r| {
                    r.is_some_and(|r| {
                        r.change_set == *change
                            && r.approved_height == approved
                            && r.status == ChangeSetStatusV1::Scheduled
                            && r.attestations.is_empty()
                    })
                }))
        })?;
    }
    same_certified_block(network, cut)?;
    Ok(())
}

fn peer_config(peer: &NetworkPeer) -> Result<(PathBuf, PathBuf)> {
    let store = peer.kura_store_dir();
    let dir = store
        .parent()
        .ok_or_else(|| eyre!("missing seat directory"))?;
    let config = fs::read_dir(dir)?
        .map(|entry| -> Result<_> {
            let entry = entry?;
            let name = entry.file_name();
            let number = name
                .to_str()
                .and_then(|n| n.strip_prefix("run-"))
                .and_then(|n| n.strip_suffix("-config.toml"))
                .and_then(|n| n.parse::<u32>().ok());
            Ok(number.map(|n| (n, entry.path())))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .max_by_key(|(n, _)| *n)
        .ok_or_else(|| eyre!("missing run-specific seat configuration"))?
        .1;
    Ok((config, dir.to_owned()))
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(from)?.is_dir(),
        "expected a regular fixture directory"
    );
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            ensure!(
                ty.is_file(),
                "unexpected special entry in stopped fixture store"
            );
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn fresh_schedule(f: &Fixture, change: &ChangeSetV1) -> Result<ChangeSetRecordV1> {
    let pending = record(&f.network.peers()[0], &change.id()?.to_string())?
        .ok_or_else(|| eyre!("G3 schedule missing"))?;
    ensure!(
        pending.change_set == *change
            && pending.status == ChangeSetStatusV1::Scheduled
            && pending.attestations.is_empty(),
        "support requires the exact fresh G3 schedule"
    );
    Ok(pending)
}

/// Relay each validator's own support for the exact G3 schedule. Carry paid work to its
/// effective block, respecting both clocks, and compare the selected successor on all seats.
pub(super) fn attest_and_activate(f: &Fixture, change: &ChangeSetV1) -> Result<()> {
    let network = &f.network;
    let id = change.id()?;
    let before = CertifiedCut::capture(f)?;
    ensure!(
        before.selection == change.predecessor,
        "unexpected predecessor"
    );
    let pending = fresh_schedule(f, change)?;
    for peer in network.peers() {
        ensure!(
            record(peer, &id.to_string())?.as_ref() == Some(&pending)
                && tip(&peer.client())? == before.block.height(),
            "G3 schedule or tip changed before support for {id}"
        );
    }
    let relay = network.client();
    let scheduled = governed::ScheduledChangeSet {
        id,
        change_set: change.clone(),
    };
    governed::attest_on_every_validator(network, &relay, &scheduled)?;
    let effective = change.effective_height;
    let after_proposal = pending
        .proposed_ms
        .checked_add(pending.notice.ms)
        .ok_or_else(|| eyre!("notice overflow"))?;
    let after_approval = pending
        .approved_ms
        .checked_add(pending.notice.approval_cushion_ms)
        .ok_or_else(|| eyre!("approval cushion overflow"))?;
    let earliest = after_proposal.max(after_approval);
    // T3 can require >90,000 real certified blocks and a day of wall-clock notice.
    // Send normal paid work up to the predecessor. Wait out any remaining wall time
    // there. If competing traffic activated or lapsed early, inspect its real outcome.
    let remaining_blocks = effective.saturating_sub(tip(&relay)?);
    let timeout = Duration::from_millis(earliest.saturating_sub(unix_ms()?))
        + Duration::from_secs(remaining_blocks.saturating_mul(12).saturating_add(600));
    let start = Instant::now();
    let mut sequence = 0u64;
    while tip(&relay)? < effective {
        ensure!(
            start.elapsed() < timeout,
            "change set {id} did not reach its effective block"
        );
        if tip(&relay)? == effective - 1 && unix_ms()? < earliest {
            thread::sleep(Duration::from_millis(
                earliest.saturating_sub(unix_ms()?).clamp(1, 1000),
            ));
            continue;
        }
        let carrier = iroha_data_model::isi::Log::new(
            iroha_data_model::Level::INFO,
            format!("runtime change {id} carrier {sequence}"),
        );
        let hash = relay.submit(carrier, fee())?;
        relay
            .wait_for_transaction_applied(hash, iroha::client::TransactionWaitOptions::default())?;
        sequence += 1;
    }
    let height = tip(&relay)?;
    governed::await_height_on_every_peer(network, height)?;
    same_certified_block(network, effective)?;
    for peer in network.peers() {
        let row =
            record(peer, &id.to_string())?.ok_or_else(|| eyre!("record for {id} disappeared"))?;
        ensure!(
            row.status == ChangeSetStatusV1::Activated(effective)
                && row.change_set == *change
                && row.attestations.len() == 4,
            "change set {id} at effective block {effective} has status {:?}",
            row.status
        );
        let selected = selection(peer)?;
        ensure!(selected.id()? == change.successor, "unexpected successor");
        ensure!(
            tip(&peer.client())? == height,
            "tip moved during activation check"
        );
    }
    Ok(())
}

pub(super) fn activate(f: &Fixture, change: &ChangeSetV1) -> Result<()> {
    let network = &f.network;
    let id = change.id()?;
    preserve_g3(f, change, fresh_schedule(f, change)?.approved_height)?;
    attest_and_activate(f, change)?;
    let effective = change.effective_height;
    for peer in network.peers() {
        let selected = selection(peer)?;
        let catalog = iroha_core::runtime::release_catalog()?;
        for wire in [
            InstallKagemushaSpartanProgramsV1::WIRE_ID,
            ActivateKagemushaSpartanV1::WIRE_ID,
            UnloadKagemushaSpartanV1::WIRE_ID,
            KagemushaWalletLedgerV1::WIRE_ID,
        ] {
            ensure!(
                selected.bindings.iter().any(|b| b.wire_id == wire
                    && catalog.native_module(&b.implementation) == Some(bootstrap::SPARTAN)),
                "missing Spartan binding {wire}"
            );
        }
        ensure!(
            selected
                .installed_storage
                .contains(&catalog.world_storage["world.kagemusha_spartan_programs"]),
            "Spartan program storage is absent"
        );
    }
    let boundary = decision::certified_cut(f, effective)?;
    fs::write(
        network.env_dir().join("spartan-activated.json"),
        json::to_vec(&norito::json!({
            "change_set": (id.to_string()), "successor":(change.successor.to_string()), "height":effective,
            "block_hash":(boundary.header().hash().to_string()),
            "world_state_root":(hex::encode(boundary.commitment().execution.world_state_root.payload()))
        }))?,
    )?;
    Ok(())
}

/// Compare a stopped store to the exact frame that this seat served at the authenticated cut.
fn verify_copied_tip(
    storage: &Path,
    height: u64,
    expected_frame: iroha_crypto::Hash,
) -> Result<()> {
    let last = height
        .checked_sub(1)
        .ok_or_else(|| eyre!("empty replay history"))?;
    let mut store = BlockStore::open_read_only(Kura::canonical_storage_path(storage))?;
    ensure!(store.read_index_count()? == height, "copy has another tip");
    let mut index = [BlockIndex::default()];
    store.read_block_indices(last, &mut index)?;
    let raw = store.block_bytes(index[0].start, index[0].length)?;
    ensure!(
        iroha_crypto::Hash::new(raw) == expected_frame,
        "copy differs from the seat's certified terminal frame"
    );
    Ok(())
}

/// The daemon reads this selection from the matched replay's final World. Its SoraFS
/// activation verdict is unrelated to a Parliament upgrade.
fn check_replay(report: &Value, snapshot: u64, height: u64, selected: SelectionId) -> Result<()> {
    let final_world = &report["sorafs_authority_inventory"];
    ensure!(
        snapshot > 0
            && snapshot < height
            && report["outcome"].as_str() == Some("matched")
            && report["start"]["height"].as_u64() == Some(snapshot)
            && report["start"]["source"].as_str() == Some("snapshot")
            && report["tip_height"].as_u64() == Some(height)
            && report["replayed_to"].as_u64() == Some(height)
            && final_world["height"].as_u64() == Some(height)
            && final_world["selection_id"].as_str() == Some(selected.to_string().as_str()),
        "strict replay did not reproduce the certified span and selection"
    );
    Ok(())
}

fn replay_stopped_copies(f: &Fixture) -> Result<CertifiedCut> {
    let network = &f.network;
    let original = CertifiedCut::capture(f)?;
    let block = &original.block;
    let height = block.height();
    let snapshots = network.env_dir().join(G3_SNAPSHOTS);
    let start: u64 = fs::read_to_string(snapshots.join("height"))?.parse()?;
    ensure!(start > 0 && start < height, "no post-snapshot history");
    f.runtime.block_on(network.shutdown());
    let output = network.env_dir().join("parliament-strict-replay");
    fs::create_dir(&output)?;
    for (seat, (peer, &terminal_frame)) in network.peers().iter().zip(&original.frames).enumerate()
    {
        let copy = output.join(seat.to_string());
        fs::create_dir(&copy)?;
        copy_tree(&peer.kura_store_dir(), &copy.join("storage"))?;
        verify_copied_tip(&copy.join("storage"), height, terminal_frame)
            .wrap_err_with(|| format!("checking stopped copy for seat {seat}"))?;
        let snapshot = snapshots.join(seat.to_string());
        let (config, dir) = peer_config(peer)?;
        let mut overlay = toml::Table::new();
        overlay.insert(
            "extends".into(),
            toml::Value::Array(vec![toml::Value::String(config.display().to_string())]),
        );
        let mut kura = toml::Table::new();
        kura.insert("init_mode".into(), "strict".into());
        kura.insert(
            "store_dir".into(),
            copy.join("storage").display().to_string().into(),
        );
        overlay.insert("kura".into(), kura.into());
        let mut snap = toml::Table::new();
        snap.insert("store_dir".into(), snapshot.display().to_string().into());
        overlay.insert("snapshot".into(), snap.into());
        let config = copy.join("replay.toml");
        fs::write(&config, toml::to_string(&overlay)?)?;
        let run = Command::new(&f.daemon)
            .arg("--config")
            .arg(config)
            .arg("--check-replay")
            .env_remove("KURA_STORE_DIR")
            .env_remove("SNAPSHOT_STORE_DIR")
            .env_remove("SNAPSHOT_MODE")
            .env("IROHA_SKIP_BIND_CHECKS", "1")
            .current_dir(dir)
            .output()?;
        ensure!(
            run.status.success(),
            "strict replay of stopped seat {seat} failed with {}",
            run.status
        );
        let stdout = String::from_utf8(run.stdout)?;
        let report: Value = json::from_json(
            stdout
                .lines()
                .rev()
                .find(|l| l.trim_start().starts_with('{'))
                .ok_or_else(|| eyre!("missing replay report"))?,
        )?;
        check_replay(&report, start, height, original.selection)
            .wrap_err_with(|| format!("checking replay of seat {seat}"))?;
        fs::write(
            copy.join("verified.json"),
            json::to_vec(&norito::json!({
                "seat":seat, "height":height, "block_hash":(block.header().hash().to_string()), "seat_frame_hash":(terminal_frame.to_string()),
                "selection_id":(original.selection.to_string()), "certified_result":(hex::encode(block.result().0)),
                "world_state_root":(hex::encode(block.commitment().execution.world_state_root.payload())), "replay":report
            }))?,
        )?;
    }
    Ok(original)
}

/// Replay every successor from the approved C10 schedule, then restart the retained stores.
pub(super) fn replay_upgrades(f: &Fixture) -> Result<()> {
    let original = replay_stopped_copies(f)?;
    original.restart_retained(f)?;
    fs::write(
        f.network
            .env_dir()
            .join("parliament-strict-replay/retained.json"),
        json::to_vec(&norito::json!({
            "restored_seats": (original.frames.len()),
            "height": (original.block.height()),
            "block_hash": (original.block.header().hash().to_string()),
            "certified_result": (hex::encode(original.block.result().0)),
            "world_state_root": (hex::encode(original.block.execution().world_state_root.payload())),
            "selection_id": (original.selection.to_string())
        }))?,
    )?;
    Ok(())
}

pub(super) fn full_campaign(f: &Fixture, change: &ChangeSetV1) -> Result<()> {
    activate(f, change)?;
    monetary::pay_once(f).wrap_err("Spartan monetary qualification")?;
    replay_stopped_copies(f)?;
    Ok(())
}

#[test]
#[ignore = "four listening validators; independent milestone before wallet originals"]
fn real_g3_then_four_attestations_activate_spartan() -> Result<()> {
    let f = predecessor()?;
    println!("PARLIAMENT_MILESTONE scoped predecessor certified on all four seats");
    let parliament = bootstrap::activate(&f)?;
    println!(
        "PARLIAMENT_MILESTONE release refused fixture certificate; Parliament activated at {}",
        parliament.effective_height
    );
    let change = decision::enact(&f, &parliament)?;
    println!(
        "PARLIAMENT_MILESTONE Enacted and approved exact Schedule({})",
        change.id()?
    );
    activate(&f, &change)?;
    println!(
        "PARLIAMENT_MILESTONE Spartan Activated({}) on all four seats",
        change.effective_height
    );
    Ok(())
}

#[test]
#[ignore = "requires four validators and genuine scheme and wallet originals for their signed genesis"]
fn real_g3_through_spartan_payout_and_four_strict_replays() -> Result<()> {
    let f = predecessor()?;
    let parliament = bootstrap::activate(&f)?;
    let change = decision::enact(&f, &parliament)?;
    full_campaign(&f, &change)
}

#[test]
fn strict_replay_requires_the_original_snapshot_successors_and_selection() -> Result<()> {
    let selected = SelectionId([0x41; 32]);
    let report = norito::json!({
        "outcome": "matched",
        "start": {"height": 7, "source": "snapshot"},
        "tip_height": 12,
        "replayed_to": 12,
        "sorafs_authority_inventory": {"height": 12, "selection_id": (selected.to_string())}
    });
    check_replay(&report, 7, 12, selected)?;
    assert!(check_replay(&report, 8, 12, selected).is_err());
    assert!(check_replay(&report, 7, 11, selected).is_err());
    assert!(check_replay(&report, 7, 12, SelectionId([0x42; 32])).is_err());
    for (key, value) in [
        ("outcome", Value::from("diverged")),
        ("start", norito::json!({"height": 7, "source": "genesis"})),
        ("tip_height", Value::from(13_u64)),
        ("replayed_to", Value::from(11_u64)),
        ("sorafs_authority_inventory", Value::Null),
    ] {
        let mut changed = report.clone();
        *changed.get_mut(key).expect("report field") = value;
        assert!(check_replay(&changed, 7, 12, selected).is_err(), "{key}");
    }
    let mut empty = report;
    *empty.get_mut("start").expect("start") = norito::json!({"height": 12, "source": "snapshot"});
    assert!(check_replay(&empty, 12, 12, selected).is_err());
    Ok(())
}

#[test]
fn stopped_store_requires_the_same_height_and_terminal_frame() -> Result<()> {
    use iroha_data_model::{
        account::AccountId, block::SignedBlock, isi::Log, transaction::TransactionBuilder,
    };
    let directory = tempfile::tempdir()?;
    let key = iroha_crypto::KeyPair::random();
    let transaction =
        TransactionBuilder::new_genesis(AccountId::new(key.public_key().clone()), fee())
            .with_instructions([Log::new(
                iroha_data_model::Level::INFO,
                "terminal frame".to_owned(),
            )])
            .sign(key.private_key());
    let block = SignedBlock::try_genesis(vec![transaction], key.private_key(), None, None)?;
    let expected = iroha_crypto::Hash::new(block.encode_wire()?);
    {
        let mut store = BlockStore::new(Kura::canonical_storage_path(directory.path()));
        store.create_files_if_they_do_not_exist()?;
        store.append_block_to_chain(&block)?;
    }
    verify_copied_tip(directory.path(), 1, expected)?;
    assert!(verify_copied_tip(directory.path(), 2, expected).is_err());
    assert!(
        verify_copied_tip(directory.path(), 1, iroha_crypto::Hash::new(b"other seat")).is_err()
    );
    Ok(())
}
