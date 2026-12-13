//! Generate complete native-ledger projections for the Makoto instruction executor.
//! The output directory contains signed proposals and separate opening/closing snapshots.
//! FASTPQ source ownership is retained through the component-fixture API. This exercise
//! covers signed instruction handlers and the direct fee burn, before block scheduling.
//!
//! Run `cargo run -p iroha_core --features dev-tools,iroha-core-tests --example makoto_world_execution -- OUTPUT_DIR`.
mod makoto_world_support;
use iroha_core::{
    gas::{DEFAULT_ZK_GAS, meter_instruction},
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{State, World, WorldBlock, WorldReadOnly},
    sumeragi::{commitment::event_commitment, payload},
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    Level, NetworkId,
    block::{
        BlockHeader, BlockSignatures,
        builder::BlockBuilder,
        consensus::{RootFeePolicy, SumeragiGenesisContextParameters},
    },
    isi::error::InstructionExecutionError,
    parameter::{
        CustomParameter, Parameter, Parameters,
        system::{
            ConsensusFingerprint, ConsensusHandshakeMetadata, SumeragiConsensusMode,
            consensus_metadata,
        },
    },
    prelude::*,
    sumeragi_finality::WorldStateSnapshotV1,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
};
use makoto_world_support::{Rows, changes, hex, rows};
use mv::storage::StorageReadOnly;
use std::{env, error::Error, fs, path::Path, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn snapshot(
    state: &State,
    world: &WorldBlock<'_>,
    dir: &Path,
    label: &str,
) -> Result<(String, Rows)> {
    world.with_execution_snapshot_for_testing(
        &state.ivm_execution_budget(),
        |snapshot, native_root| -> Result<_> {
            assert_eq!(snapshot.root()?, native_root);
            let wire = norito::encode_canonical(snapshot)?;
            assert_eq!(
                WorldStateSnapshotV1::decode_bounded_canonical(&wire)?.root()?,
                native_root
            );
            let root = hex(native_root.as_ref());
            fs::write(dir.join(format!("{label}.nrt")), wire)?;
            fs::write(dir.join(format!("{label}.root")), format!("{root}\n"))?;
            Ok((root, rows(snapshot)))
        },
    )?
}
fn main() -> Result<()> {
    let dir = env::args_os().nth(1).ok_or("expected output directory")?;
    let dir = Path::new(&dir);
    iroha_data_model::isi::set_instruction_registry(
        iroha_data_model::instruction_registry::default(),
    );
    let genesis = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([7; 32]));
    let parent = genesis;
    let network = NetworkId::from_genesis_hash(genesis);
    let keys = [42u8, 43].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519));
    let accounts = keys
        .each_ref()
        .map(|key| AccountId::new(key.public_key().clone()));
    let owner = &accounts[0];
    let mut uuid = [5; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    let id = AssetDefinitionId::from_uuid_bytes(uuid)?;
    let assets = accounts
        .each_ref()
        .map(|a| AssetId::new(id.clone(), a.clone()));
    let domain = Domain::new(iroha_model_base::domain::DomainId::try_new(
        "test",
        "universal",
    )?)
    .build(owner);
    let mut secondary_uuid = uuid;
    secondary_uuid[15] += 1;
    let secondary = AssetDefinitionId::from_uuid_bytes(secondary_uuid)?;
    let secondary_assets = accounts
        .each_ref()
        .map(|a| AssetId::new(secondary.clone(), a.clone()));
    let definitions = [(id.clone(), "fee"), (secondary.clone(), "secondary")].map(|(id, name)| {
        AssetDefinition::numeric(
            id,
            name,
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(owner)
    });
    let state = State::new_with_chain_and_network_id_for_testing(
        World::with(
            [domain],
            accounts
                .each_ref()
                .map(|a| Account::new(a.clone()).build(owner)),
            definitions,
        ),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        "world-execution".parse()?,
        network,
    );
    // Prepare the exact retained parameter graph via the real genesis handlers.
    // All later overlays belong to the same State and finite allocation pool.
    let parameters = {
        let mut block = state.try_block(BlockHeader::new(1.try_into()?, None, None, 0, 0))?;
        let mut batch = block.try_transaction()?;
        let handshake = ConsensusHandshakeMetadata {
            mode: SumeragiConsensusMode::Permissioned,
            block_cadence_ms: 1000.try_into()?,
            wire_protocol_version: u32::from(iroha_data_model::sumeragi::PROTOCOL_VERSION),
            consensus_fingerprint: ConsensusFingerprint::new([0xab; 32]),
            sumeragi_context: SumeragiGenesisContextParameters::recommended(),
        };
        handshake.validate()?;
        let json = norito::json::to_value(&handshake)?;
        let param = CustomParameter::new(
            consensus_metadata::handshake_meta_id(),
            Json::from_norito_value_ref(&json)?,
        );
        SetParameter::new(Parameter::Custom(param)).execute(owner, &mut batch)?;
        let fee = RootFeePolicy {
            fee_asset_id: id.clone(),
            fee_sink_account_id: accounts[1].clone(),
            sponsor_vault_custody_account_id: accounts[1].clone(),
            successful_claim_fee_exempt_authorities: Default::default(),
            base_fee: Quantity::from(2u32),
            per_byte_fee: Quantity::zero(),
            per_instruction_fee: Quantity::one(),
            per_gas_unit_fee: Quantity::one(),
        };
        SetParameter::new(Parameter::Custom(fee.into_custom_parameter()?))
            .execute(owner, &mut batch)?;
        batch.apply();
        block.world().parameters.get().clone()
    };
    let log = |msg: &str| InstructionBox::from(Log::new(Level::INFO, msg.to_owned()));
    let mint = |n: u32| InstructionBox::from(Mint::asset_quantity(n, assets[0].clone()));
    let burn = |n: u32| InstructionBox::from(Burn::asset_quantity(n, assets[0].clone()));
    let transfer = |n: u32| {
        InstructionBox::from(Transfer::asset_quantity(
            assets[0].clone(),
            n,
            accounts[1].clone(),
        ))
    };
    let cases = [
        ("log_only", vec![log("hello")], false),
        ("mint", vec![mint(50)], false),
        ("burn", vec![burn(10)], false),
        ("transfer", vec![transfer(30)], false),
        ("rollback", vec![mint(100), burn(20000)], false),
        ("zero_mint", vec![mint(0)], false),
        ("fee_depletion", vec![log("hello")], false),
        ("rollback_fee_depletion", vec![burn(20000)], false),
        (
            "distinct_transfer_all",
            vec![
                Transfer::asset_quantity(secondary_assets[0].clone(), 1000u32, accounts[1].clone())
                    .into(),
            ],
            true,
        ),
        (
            "distinct_mint",
            vec![Mint::asset_quantity(50u32, secondary_assets[1].clone()).into()],
            true,
        ),
        (
            "distinct_burn_all",
            vec![Burn::asset_quantity(1000u32, secondary_assets[0].clone()).into()],
            true,
        ),
    ];
    for (name, instructions, distinct) in cases {
        let dir = dir.join(name);
        fs::create_dir_all(&dir)?;
        let header = BlockHeader::new(2.try_into()?, Some(parent), None, 2000, 0);
        let mut block = state.try_block(header)?;
        *block.world.parameters.get_mut() = parameters.clone();
        let mut seed = block.try_transaction()?;
        let payer_quantity = match name {
            "fee_depletion" => 16,
            "rollback_fee_depletion" => 153,
            _ => 10000u32,
        };
        for (asset, amount) in assets.iter().zip([payer_quantity, 1000]) {
            Mint::asset_quantity(amount, asset.clone()).execute(owner, &mut seed)?;
        }
        let (selected_id, selected_assets, selected_uuid) = if distinct {
            Mint::asset_quantity(1000u32, secondary_assets[0].clone()).execute(owner, &mut seed)?;
            (&secondary, &secondary_assets, secondary_uuid)
        } else {
            (&id, &assets, uuid)
        };
        seed.apply();
        let opening_events = block.execution_events_for_testing().len();
        let definition = block.world().asset_definition(selected_id)?;
        let fee_definition = block.world().asset_definition(&id)?;
        fs::write(
            dir.join("definition.bare"),
            norito::codec::encode_adaptive(&definition),
        )?;
        fs::write(
            dir.join("fee-definition.bare"),
            norito::codec::encode_adaptive(&fee_definition),
        )?;
        let params: &Parameters = block.world().parameters.get();
        fs::write(
            dir.join("parameters.bare"),
            norito::codec::encode_adaptive(params),
        )?;
        let paths: Vec<_> = block
            .world()
            .smart_contract_state()
            .iter()
            .map(|(k, _)| k.clone())
            .collect();
        fs::write(
            dir.join("contract-keys.bare"),
            norito::codec::encode_adaptive(&paths),
        )?;
        let account_rows = keys
            .iter()
            .zip(selected_assets)
            .map(|(key, asset)| {
                let quantity = block
                    .world()
                    .assets()
                    .get(asset)
                    .map(|value| value.0.to_string());
                norito::json!({"key": (hex(key.public_key().to_bytes().1)), "balance": (quantity)})
            })
            .collect::<Vec<_>>();
        let holdings = assets
            .each_ref()
            .map(|a| block.world().assets().get(a).unwrap().0.to_string());
        fs::write(
            dir.join("fee-holdings.json"),
            norito::json::to_string(&holdings.to_vec())?,
        )?;
        let opening = norito::json!({"parent_height":1,"parent_hash":(hex(parent.as_ref())),"parent_result":(hex(Hash::prehashed([13;32]).as_ref())),"definition":(hex(&selected_uuid)),"max_scale":(definition.spec().scale().unwrap_or(28)),"accounts":account_rows});
        fs::write(dir.join("opening.json"), norito::json::to_string(&opening)?)?;
        let (pre, opening_rows) = snapshot(&state, block.world(), &dir, "opening")?;
        let count = instructions.len() as u64;
        let mut gas = 0;
        for i in &instructions {
            gas += meter_instruction(i, &DEFAULT_ZK_GAS)?;
        }
        let mut tx = TransactionBuilder::new(
            network,
            owner.clone(),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit {
                    kind: FeeChargeKind::Nexus,
                    asset_definition_id: id.clone(),
                    max_amount: 10000u32.into(),
                }],
                None,
            ),
        )
        .with_instructions(instructions);
        tx.set_creation_time(Duration::from_millis(42));
        tx.set_ttl(Duration::from_secs(60));
        let tx = tx.sign(keys[0].private_key());
        tx.verify_signature()?;
        let Executable::Instructions(signed) = tx.instructions() else {
            unreachable!()
        };
        let mut batch = block.transaction_for_fastpq_testing(Hash::from(tx.hash_as_entrypoint()));
        let result = signed
            .iter()
            .try_for_each(|i| i.clone().execute(owner, &mut batch));
        let outcome = match &result {
            Ok(()) => 1,
            Err(InstructionExecutionError::InvariantViolation(reason))
                if &**reason == "insufficient fee custody balance" =>
            {
                130
            }
            Err(InstructionExecutionError::InvariantViolation(reason))
                if &**reason == "asset mint amount must be non-zero" =>
            {
                131
            }
            other => return Err(format!("unexpected {name} instruction result {other:?}").into()),
        };
        if result.is_ok() {
            batch.apply()
        } else {
            drop(batch)
        }
        // The Global direct receipt burns the governed amount through this native handler.
        let params = block.world().parameters.get();
        let policy = params.root_fees().ok_or("missing root fee policy")?;
        let quote = iroha_data_model::block::consensus::NexusFeeScheduleInputs {
            tx_bytes_len: iroha_data_model::transaction::fee_metered_bytes(&tx)? as u64,
            instruction_count: count,
            gas_used: gas,
            base_fee: policy.base_fee.clone(),
            per_byte_fee: policy.per_byte_fee.clone(),
            per_instruction_fee: policy.per_instruction_fee.clone(),
            per_gas_unit_fee: policy.per_gas_unit_fee.clone(),
        };
        let mut fee = quote.base_fee.clone();
        for (rate, units) in [
            (&quote.per_byte_fee, quote.tx_bytes_len),
            (&quote.per_instruction_fee, quote.instruction_count),
            (&quote.per_gas_unit_fee, quote.gas_used),
        ] {
            fee = fee.checked_add(
                &rate.try_mul_decimal(&iroha_primitives::numeric::Numeric::from(units))?,
            )?;
        }
        let mut settlement = block.try_transaction()?;
        settlement.tx_call_hash = Some(Hash::from(tx.hash_as_entrypoint()));
        InstructionBox::from(Burn::asset_quantity(fee.clone(), assets[0].clone()))
            .execute(owner, &mut settlement)?;
        settlement.apply();
        let events = &block.execution_events_for_testing()[opening_events..];
        let event_root = event_commitment(events)?.map(|r| hex(r.root().as_ref()));
        for (index, event) in events.iter().enumerate() {
            let bare = norito::codec::encode_adaptive(event);
            assert_eq!(Hash::new(&bare), Hash::from(HashOf::new(event)));
            fs::write(dir.join(format!("event-{index}.bare")), bare)?;
        }
        fs::write(
            dir.join("events.nrt"),
            norito::encode_canonical(&events.to_vec())?,
        )?;
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(tx);
        let proposal = builder.build(BlockSignatures::default());
        let input = proposal
            .network_entrypoint_at(0)
            .ok_or("missing signed input")?;
        let receipt = iroha_data_model::block::consensus::NexusFeeReceipt {
            version: iroha_data_model::block::consensus::NexusFeeReceipt::VERSION,
            source_id: *Hash::from(input.hash()).as_ref(),
            dataspace_id: 0u64.into(),
            lane_id: 0u32.into(),
            block_height: 2,
            debit_source: iroha_data_model::nexus::FeeDebitSource::Account(owner.clone()),
            fee_asset_id: id.clone(),
            program_revision: None,
            lease_id: None,
            fee_amount: fee.clone(),
            settlement: iroha_data_model::block::consensus::NexusFeeSettlementV1::Burn,
            schedule: quote,
        };
        receipt.validate_for_network_input(input, 2)?;
        fs::write(dir.join("block.nrt"), payload::encode(&proposal)?)?;
        let (post, closing_rows) = snapshot(&state, block.world(), &dir, "closing")?;
        let changes = changes(&opening_rows, &closing_rows);
        let manifest = norito::json!({
            "case": name,
            "event_count": (events.len()),
            "event_root": event_root,
            "event_scope": "instruction_and_fee_handlers",
            "network_id": (hex(network.as_bytes())),
            "parent_iroha_hash": (hex(parent.as_ref())),
            "height": 2,
            "opening_root": pre,
            "closing_root": post,
            "decisions": (vec![outcome]),
            "gas": gas,
            "fee": (fee.to_string()),
            "entries": (opening_rows.len()),
            "changes": changes,
        });
        fs::write(
            dir.join("manifest.json"),
            norito::json::to_string(&manifest)?,
        )?;
        println!("{name} {outcome} {pre} {post}");
    }
    Ok(())
}
