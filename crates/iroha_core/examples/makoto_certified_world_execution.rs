//! Compare the certified World, the applied World and the original ordered events of one transfer.
//! A single-process signed genesis and quorum-certified successor exercise the native block
//! executor, retain its ordered events and store the resulting executed Kura block.
//!
//! Run `cargo run -p iroha_core --features dev-tools,iroha-core-tests --example makoto_certified_world_execution -- OUTPUT_DIR`.
mod makoto_world_support;
use iroha_core::{
    state::{World, WorldReadOnly},
    sumeragi::{
        commitment::event_commitment,
        payload,
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    asset::AssetBalancePolicy,
    block::consensus::RootFeePolicy,
    parameter::Parameter,
    prelude::*,
    sumeragi_finality::{WorldStateElementKindV1, WorldStateSnapshotV1},
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
};
use makoto_world_support::{changes, hex, rows};
use mv::storage::StorageReadOnly;
use std::{env, error::Error, fs, path::Path, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn scan_applied(state: &iroha_core::state::State) -> Result<Vec<u8>> {
    let budget = state.ivm_execution_budget();
    let world = state.world.try_block(&budget)?;
    Ok(
        world.with_execution_snapshot_for_testing(&budget, |snapshot, root| {
            assert_eq!(snapshot.root().unwrap(), root);
            norito::encode_canonical(snapshot)
        })??,
    )
}
fn save_schedule(
    state: &iroha_core::state::State,
    snapshot: &WorldStateSnapshotV1,
    path: &Path,
) -> Result<()> {
    let view = state.world_view();
    let schedule = view.consensus_schedule();
    let hash = iroha_data_model::sumeragi_finality::world_state_value_hash_v1(schedule)?;
    let row = snapshot
        .entries
        .iter()
        .find(|entry| entry.field_id == "world.consensus_schedule")
        .ok_or("missing schedule cell")?;
    assert_eq!(
        (row.kind, row.key_hash, row.value_hash),
        (WorldStateElementKindV1::Cell, None, hash)
    );
    fs::write(
        path,
        norito::codec::encode_bare_with_layout(schedule, norito::core::WireLayout::Compact)?,
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let output = env::args_os().nth(1).ok_or("expected output directory")?;
    let output = Path::new(&output);
    fs::create_dir_all(output)?;
    let keys = [42u8, 43].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519));
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let mut cfg = TestChainConfig::new(World::new(), 1_000);
    cfg.clock_bootstrap_in_genesis = true;
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    let id = nexus.fees.fee_asset_id.clone();
    nexus.fees.base_fee = 2u32.into();
    nexus.fees.per_instruction_fee = Quantity::one();
    nexus.fees.per_gas_unit_fee = Quantity::one();
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.fee_sink_account_id = accounts[1].clone();
    cfg.genesis_parameters.push(Parameter::Custom(
        nexus.fees.clone().into_custom_parameter()?,
    ));
    cfg.nexus = Some(nexus);
    for a in &accounts {
        cfg.genesis_instructions
            .push(Register::account(Account::new(a.clone())).into());
    }
    cfg.genesis_instructions.push(
        Register::asset_definition(AssetDefinition::numeric(
            id.clone(),
            "xor",
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    );
    let assets = accounts
        .each_ref()
        .map(|a| AssetId::new(id.clone(), a.clone()));
    for (a, q) in assets.iter().zip([10000u32, 1000]) {
        cfg.genesis_instructions
            .push(Mint::asset_quantity(q, a.clone()).into());
    }
    cfg.genesis_instructions.push(
        Grant::account_permission(
            iroha_executor_data_model::permission::query::CanReadCertifiedOriginals,
            accounts[0].clone(),
        )
        .into(),
    );
    let mut chain = CertifiedTestChain::start(cfg).map_err(|e| format!("{e:?}"))?;
    let state = chain.state().clone();
    let genesis = chain.genesis().canonical_wire()?.into_vec();
    fs::write(output.join("genesis.wire"), genesis)?;
    let pre = scan_applied(&state)?;
    let opening = WorldStateSnapshotV1::decode_bounded_canonical(&pre)?;
    let before = opening.root()?;
    fs::write(output.join("opening.nrt"), pre)?;
    save_schedule(&state, &opening, &output.join("consensus-schedule.bare"))?;
    let view = state.world_view();
    assert_eq!(
        view.assets()
            .get(&assets[0])
            .ok_or("missing genesis holding")?
            .0,
        Quantity::from(10000u32)
    );
    let params = view.parameters();
    let policy = RootFeePolicy::from_parameters(params)?.ok_or("missing governed fee policy")?;
    assert_eq!(policy.fee_asset_id, id);
    fs::write(
        output.join("parameters.bare"),
        norito::codec::encode_adaptive(params),
    )?;
    let def = view.asset_definition(&id)?;
    for name in ["definition.bare", "fee-definition.bare"] {
        fs::write(output.join(name), norito::codec::encode_adaptive(&def))?;
    }
    let ks: Vec<_> = view
        .smart_contract_state()
        .iter()
        .map(|(k, _)| k.clone())
        .collect();
    fs::write(
        output.join("contract-keys.bare"),
        norito::codec::encode_adaptive(&ks),
    )?;
    drop(view);
    let parent = chain.committed(1);
    let account_rows=keys.iter().zip(["10000","1000"]).map(|(key,balance)|norito::json!({"key":(hex(key.public_key().to_bytes().1)),"balance":balance})).collect::<Vec<_>>();
    let json = norito::json!({"parent_height":1,"parent_hash":(hex(&parent.core_hash().0)),"parent_result":(hex(&parent.result().0)),"definition":(hex(&id.aid_bytes())),"max_scale":(def.spec().scale().unwrap_or(28)),"accounts":account_rows});
    fs::write(output.join("opening.json"), norito::json::to_string(&json)?)?;
    fs::write(output.join("fee-holdings.json"), b"[\"10000\",\"1000\"]")?;
    let mut tx = TransactionBuilder::new(
        chain.network_id(),
        accounts[0].clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit {
                kind: FeeChargeKind::Nexus,
                asset_definition_id: id.clone(),
                max_amount: 10000u32.into(),
            }],
            None,
        ),
    )
    .with_instructions([Transfer::asset_quantity(
        assets[0].clone(),
        30u32,
        accounts[1].clone(),
    )]);
    let created = chain.genesis().header().creation_time() + Duration::from_millis(1);
    tx.set_creation_time(created);
    tx.set_ttl(Duration::from_secs(60));
    let tx = tx.sign(keys[0].private_key());
    tx.verify_signature()?;
    let proposal = chain.proposal(None, vec![tx]);
    fs::write(output.join("block.nrt"), payload::encode(&proposal)?)?;
    let mut pending = chain.begin_proposal(proposal, Default::default())?;
    let (event_root, event_count, event_wire) = pending.inspect(|p| {
        let events = p.state.execution_events_for_testing();
        let root = event_commitment(events)
            .unwrap()
            .map(|r| hex(r.root().as_ref()));
        (
            root,
            events.len(),
            norito::encode_canonical(&events.to_vec()).unwrap(),
        )
    })?;
    let committed = pending.publish(Signers::Quorum)?;
    drop(pending);
    let x = &committed.commitment().execution;
    assert_eq!(x.parent_world_state_root, before);
    assert_eq!(
        x.event_commitment.as_ref().map(|r| hex(r.root().as_ref())),
        event_root
    );
    assert_eq!(
        x.event_commitment
            .as_ref()
            .map_or(0, |r| r.leaf_count().get()),
        event_count as u64
    );
    let (_, result) = committed
        .block()
        .network_execution_output_at(0)
        .ok_or("missing network output")?;
    assert!(result.result().is_ok(), "{:?}", result.result());
    let cut = state.with_native_resource_names_snapshot_v1(
        &committed,
        &accounts[0],
        &state.ivm_execution_budget(),
        |s, _, _, _| norito::encode_canonical(s).map_err(|e| e.to_string()),
    )?;
    let closing = WorldStateSnapshotV1::decode_bounded_canonical(&cut)?;
    assert_eq!(x.world_state_root, closing.root()?);
    save_schedule(
        &state,
        &closing,
        &output.join("closing-consensus-schedule.bare"),
    )?;
    let applied = scan_applied(&state)?;
    let applied_snapshot = WorldStateSnapshotV1::decode_bounded_canonical(&applied)?;
    fs::write(output.join("closing.nrt"), cut)?;
    fs::write(output.join("applied.nrt"), applied)?;
    fs::write(output.join("events.nrt"), event_wire)?;
    fs::write(
        output.join("2.wire"),
        committed.block().canonical_wire()?.into_vec(),
    )?;
    let opening_rows = rows(&opening);
    let closing_rows = rows(&closing);
    let applied_rows = rows(&applied_snapshot);
    let publication_changes = changes(&closing_rows, &applied_rows);
    let publication_count = publication_changes.len();
    let meta = norito::json!({
        "case": "certified_transfer",
        "height": 2,
        "parent_time_ms": (u64::try_from(parent.block().header().creation_time().as_millis())?),
        "block_time_ms": (u64::try_from(committed.block().header().creation_time().as_millis())?),
        "network_id": (hex(chain.network_id().as_bytes())),
        "parent_iroha_hash": (hex(parent.block_hash().as_ref())),
        "opening_root": (hex(before.as_ref())),
        "closing_root": (hex(x.world_state_root.as_ref())),
        "applied_root": (hex(applied_snapshot.root()?.as_ref())),
        "event_root": event_root,
        "event_count": event_count,
        "result": (hex(&committed.result().0)),
        "decisions": (vec![1u8]),
        "execution_changes": (changes(&opening_rows, &closing_rows)),
        "publication_changes": publication_changes,
    });
    fs::write(
        output.join("manifest.json"),
        norito::json::to_string(&meta)?,
    )?;
    println!(
        "Verified certified transfer at height 2, {event_count} events and {publication_count} publication writes"
    );
    Ok(())
}
