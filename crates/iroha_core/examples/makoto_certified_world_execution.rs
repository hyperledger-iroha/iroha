//! Compare the certified World, the applied World and the original ordered events of one transfer.
//! A single-process signed genesis and quorum-certified successor exercise the native block
//! executor, retain its ordered events and store the resulting executed Kura block.
//!
//! Run `cargo run -p iroha_core --features dev-tools,iroha-core-tests --example makoto_certified_world_execution -- OUTPUT_DIR`.
#[path = "makoto_world_support/account_metadata.rs"]
mod account_metadata;
#[path = "makoto_world_support/application.rs"]
mod application;
#[path = "makoto_world_support/contract_state.rs"]
mod contract_state;
#[path = "makoto_world_support/genesis_anchor.rs"]
mod genesis_anchor;
#[path = "makoto_round_support/genesis_world.rs"]
mod genesis_world;
mod makoto_world_support;
#[path = "makoto_round_support/participant.rs"]
mod participant;
#[path = "makoto_world_support/queue.rs"]
mod queue;
#[path = "makoto_world_support/separate_assets.rs"]
mod separate_assets;
#[path = "makoto_round_support/view_change.rs"]
mod view_change;
use iroha_core::{
    state::{World, WorldReadOnly},
    sumeragi::{
        commitment::{WorldStateTransition, event_commitment, execution_commitment},
        payload,
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    asset::AssetBalancePolicy,
    block::consensus::{ExecKv, ExecWitness, RootFeePolicy},
    parameter::Parameter,
    prelude::*,
    sumeragi_finality::{
        ConsensusSchedule, ScheduleOutcome, ScheduledSlot, WorldStateElementKindV1,
        WorldStateSnapshotV1,
    },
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

/// Pure lag-two transition with a valid committee inherited from this chain.
/// Only the pure schedule corpus uses these intentionally different byte limits.
fn parameter_lag(output: &Path, source: &[ScheduledSlot], outcome: &ScheduleOutcome) -> Result<()> {
    fs::create_dir_all(output)?;
    let mut slots = source.to_vec();
    for (slot, reduction) in slots.iter_mut().zip([96, 64, 32]) {
        let ScheduledSlot::Ready(ready) = slot else {
            return Err("pure schedule requires ready slots".into());
        };
        ready.params.max_block_bytes = ready
            .params
            .max_block_bytes
            .checked_sub(reduction)
            .ok_or("block limit too small")?;
    }
    let parent = ConsensusSchedule::from_owned_entries(slots)?;
    let mut original = outcome.clone();
    original.next = parent
        .get(outcome.height + 1)
        .ok_or("retained slot absent")?
        .clone();
    let successor = parent.advanced(&original)?;
    assert!(
        parent.advanced(outcome).is_err(),
        "the unchanged live outcome would replace the fixture's already scheduled parameters"
    );
    let limits: Vec<_> = successor
        .entries()
        .iter()
        .map(|s| s.params().max_block_bytes)
        .collect();
    assert!(limits[0] != limits[1] && limits[1] != limits[2] && limits[0] != limits[2]);
    fs::write(
        output.join("opening.bare"),
        norito::codec::encode_adaptive(&parent),
    )?;
    fs::write(
        output.join("closing.bare"),
        norito::codec::encode_adaptive(&successor),
    )?;
    fs::write(
        output.join("outcome.nrt"),
        norito::encode_canonical(&original)?,
    )?;
    fs::write(
        output.join("rejected-outcome.nrt"),
        norito::encode_canonical(outcome)?,
    )?;
    let metadata = norito::json!({
        "height": (outcome.height),
        "opening_hash": (hex(iroha_data_model::sumeragi_finality::world_state_value_hash_v1(&parent)?.as_ref())),
        "closing_hash": (hex(iroha_data_model::sumeragi_finality::world_state_value_hash_v1(&successor)?.as_ref())),
        "max_block_bytes": limits,
    });
    fs::write(
        output.join("manifest.json"),
        norito::json::to_string(&metadata)?,
    )?;
    Ok(())
}

fn configured_chain(
    accounts: &[AccountId; 2],
    payer: u32,
) -> Result<(CertifiedTestChain, AssetDefinitionId, [AssetId; 2])> {
    chain_with_metadata_permission(accounts, payer, false)
}
fn chain_with_metadata_permission(
    accounts: &[AccountId; 2],
    payer: u32,
    delegate: bool,
) -> Result<(CertifiedTestChain, AssetDefinitionId, [AssetId; 2])> {
    configuration(accounts, payer, delegate, None, false)
}

fn configuration(
    accounts: &[AccountId; 2],
    payer: u32,
    delegate: bool,
    business: Option<(&AssetDefinitionId, separate_assets::Mode)>,
    seed: bool,
) -> Result<(CertifiedTestChain, AssetDefinitionId, [AssetId; 2])> {
    let mut cfg = TestChainConfig::new(World::new(), 1_000);
    if contract_state::seeded() && seed {
        // Derive the same address as the unseeded signed genesis, then open the
        // chain over populated durable rows. The worker certifies all successors.
        let (initial, _, _) = configuration(accounts, payer, delegate, business, false)?;
        contract_state::seed(&mut cfg.world, &accounts[0], &initial)?;
    }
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
    for a in accounts {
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
    for (a, q) in assets.iter().zip([payer, 1000]) {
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
    if delegate {
        cfg.genesis_instructions.push(
            Grant::account_permission(
                iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                    account: accounts[1].clone(),
                },
                accounts[0].clone(),
            )
            .into(),
        );
    }
    if let Some((business, mode)) = business {
        separate_assets::genesis(&mut cfg, business, accounts, mode);
    }
    if contract_state::selected() {
        contract_state::permission(&mut cfg, &accounts[0]);
    }
    if refused_block() {
        cfg.genesis_parameters.push(Parameter::Transaction(
            iroha_data_model::parameter::TransactionParameter::MaxInstructions(
                std::num::NonZeroU64::new(3).ok_or("instruction limit")?,
            ),
        ));
    }
    let chain = if env::args().nth(2).as_deref() == Some("--participant") {
        let prepared = CertifiedTestChain::prepare(cfg).map_err(|e| format!("{e:?}"))?;
        CertifiedTestChain::from_prepared_with_time_source(
            prepared,
            iroha_primitives::time::TimeSource::new_system(),
        )
    } else {
        CertifiedTestChain::start(cfg)
    }
    .map_err(|e| format!("{e:?}"))?;
    Ok((chain, id, assets))
}

fn main() -> Result<()> {
    let output = env::args_os().nth(1).ok_or("expected output directory")?;
    let output = Path::new(&output);
    fs::create_dir_all(output)?;
    if env::args().nth(2).as_deref() == Some("--epoch-window") {
        return application::epoch_window(output);
    }
    let view_one = env::args().nth(2).as_deref() == Some("--view-change");
    let keys = [42u8, 43].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519));
    // Offline: enumerate contract images and record Rust's verifier verdicts.
    if env::args().nth(2).as_deref() == Some("--grammar-images") {
        return contract_state::grammar_images(output, &keys[0]);
    }
    // Offline: dump the verifier's opcode, syscall and control tables.
    if env::args().nth(2).as_deref() == Some("--verifier-tables") {
        return contract_state::verifier_tables(output);
    }
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let registration = env::args().nth(2).as_deref() == Some("--accounts");
    let metadata = env::args().nth(2).as_deref() == Some("--account-metadata");
    let remove = env::args().nth(2).as_deref() == Some("--remove-metadata");
    let delegate = remove || env::args().nth(2).as_deref() == Some("--metadata-grant");
    let contract = contract_state::selected();
    let funded = if registration || metadata || delegate || contract {
        1_000_000
    } else {
        10_000
    };
    let mode = separate_assets::Mode::parse(env::args().nth(2).as_deref());
    let business = match mode {
        Some(separate_assets::Mode::Shared) => Some(
            iroha_config::parameters::actual::Nexus::default()
                .fees
                .fee_asset_id,
        ),
        Some(_) => Some(separate_assets::business()?),
        None => None,
    };
    let (mut chain, id, assets) = configuration(
        &accounts,
        funded,
        delegate,
        business.as_ref().zip(mode),
        true,
    )?;
    if let Some(folder) = genesis_anchor::directory() {
        return genesis_anchor::write(&chain, &folder);
    }
    match env::args().nth(2).as_deref() {
        Some("--participant") => return participant::run(output, &mut chain),
        Some("--issue-queue-input") => return queue::issue(output, &chain, &keys[0], &id),
        Some("--check-queue-application") => return queue::check(output, &mut chain),
        _ => {}
    }
    let initial = iroha_core::state::State::new_for_testing(
        World::new(),
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    fs::write(output.join("default-world.nrt"), scan_applied(&initial)?)?;
    genesis_world::capture(chain.state(), &output.join("genesis-originals"))?;
    let policy_vec = chain
        .genesis()
        .da_proof_policies()
        .unwrap()
        .policies()
        .to_vec();
    fs::write(
        output.join("lane-policies.nrt"),
        norito::encode_canonical(&policy_vec)?,
    )?;
    let amx = {
        let state = chain.state();
        let staged = state.block(chain.genesis().header());
        iroha_core::sumeragi::genesis_meta::staged_genesis_nexus_amx_context_preimage(&staged)
    };
    let signed_context = &chain
        .validated_genesis()
        .consensus_metadata()
        .sumeragi_context;
    assert_eq!(
        Hash::new(&amx),
        Hash::prehashed(signed_context.nexus_amx_context_hash)
    );
    fs::write(output.join("genesis-amx.bare"), &amx)?;
    if let Some((business, mode)) = business.zip(mode) {
        return separate_assets::cases(&mut chain, &keys, &business, &id, output, mode);
    }
    if contract {
        return contract_state::cases(&mut chain, &keys, &id, output, contract_state::pointer());
    }
    if refused_block() {
        return refused_cases(&mut chain, &keys, &id, output);
    }
    if remove {
        return account_metadata::removals(&mut chain, &keys, &id, output);
    }
    if delegate {
        return account_metadata::delegated(&mut chain, &keys, &id, output);
    }
    if metadata {
        return account_metadata::cases(&mut chain, &keys, &id, output);
    }
    if registration {
        return registration_cases(&mut chain, &keys, &id, output);
    }
    capture_height(
        &mut chain,
        &keys,
        &id,
        &[vec![
            Transfer::asset_quantity(assets[0].clone(), 30u32, accounts[1].clone()).into(),
        ]],
        &[1],
        output,
        if view_one {
            Round::Timeout
        } else {
            Round::Component
        },
        10_000,
    )?;
    capture_successors(&mut chain, &keys, &id, output, view_one)
}

fn capture_successors(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    output: &Path,
    opening_round: bool,
) -> Result<()> {
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let payer = AssetId::new(id.clone(), accounts[0].clone());
    let directory = |h| -> Result<_> {
        let path = output.join(if opening_round {
            format!("fresh-height-{h}")
        } else {
            format!("height-{h}")
        });
        fs::create_dir_all(&path)?;
        fs::copy(
            output.join("genesis-amx.bare"),
            path.join("genesis-amx.bare"),
        )?;
        Ok(path)
    };
    capture_height(
        chain,
        keys,
        id,
        &[
            vec![Transfer::asset_quantity(payer.clone(), 11u32, accounts[1].clone()).into()],
            vec![Burn::asset_quantity(20_000u32, payer.clone()).into()],
        ],
        &[1, 130],
        &directory(3)?,
        Round::ordinary(opening_round),
        10_000,
    )?;
    // Business execution fits. The fee fails on that overlay, and stock
    // settlement restores the holdings before retaining the separately charged fee.
    let available = {
        let view = chain.state().world_view();
        view.assets()
            .get(&payer)
            .ok_or("missing funded payer")?
            .0
            .clone()
    };
    let transfer = available.checked_sub(&Quantity::one())?;
    capture_height(
        chain,
        keys,
        id,
        &[
            vec![Transfer::asset_quantity(payer, transfer, accounts[1].clone()).into()],
            vec![Log::new(iroha_data_model::Level::INFO, "settled".into()).into()],
        ],
        &[130, 1],
        &directory(4)?,
        Round::ordinary(opening_round),
        10_000,
    )?;
    if opening_round {
        capture_height(
            chain,
            keys,
            id,
            &[vec![
                Transfer::asset_quantity(
                    AssetId::new(id.clone(), accounts[0].clone()),
                    7u32,
                    accounts[1].clone(),
                )
                .into(),
            ]],
            &[1],
            &directory(5)?,
            Round::Fresh,
            10_000,
        )?;
        capture_height(
            chain,
            keys,
            id,
            &[vec![
                Log::new(iroha_data_model::Level::INFO, "settled again".into()).into(),
            ]],
            &[1],
            &directory(6)?,
            Round::Fresh,
            10_000,
        )?;
    }
    Ok(())
}

/// Supplemental projections use the same original result-bearing block with independent
/// witness inputs to exercise sparse-key collisions at shared prefixes and KV selection.
fn witness_cases(path: &Path, wire: &[u8], transition: WorldStateTransition) -> Result<()> {
    let block = iroha_data_model::block::decode_framed_signed_block(wire)
        .map_err(|err| format!("{err:?}"))?;
    let row = |k: &[u8], v: &[u8]| ExecKv {
        key: k.to_vec(),
        value: v.to_vec(),
    };
    let groups = [
        ("empty", vec![], vec![]),
        ("reads", vec![row(b"a", b"old"), row(b"b", b"2")], vec![]),
        ("empty_octets", vec![], vec![row(b"", b"")]),
        (
            "duplicates",
            vec![],
            vec![
                row(b"z", b"first"),
                row(b"a", b"first"),
                row(b"z", b"second"),
            ],
        ),
        (
            "mixed",
            vec![
                row(b"incidental", b"x"),
                row(b"a", b"old"),
                row(b"a", b"original"),
            ],
            vec![row(b"a", b"new"), row(b"added", b"fresh")],
        ),
        (
            "writes_only",
            vec![row(b"missing", b"v")],
            vec![row(b"other", b"")],
        ),
        (
            "shared_prefixes",
            vec![],
            (0u8..35).rev().map(|n| row(&[n], &[255 - n, n])).collect(),
        ),
    ];
    let mut values = Vec::new();
    for (name, reads, writes) in groups {
        let w = ExecWitness {
            reads,
            writes,
            ..Default::default()
        };
        let x = execution_commitment(&w, &block, &transition)?;
        let kv = |rows: &[ExecKv]| {
            rows.iter()
                .map(|item| norito::json!({"key":(hex(&item.key)), "value":(hex(&item.value))}))
                .collect::<Vec<_>>()
        };
        values.push(
            norito::json!({"case": name, "reads":(kv(&w.reads)), "writes":(kv(&w.writes)),
            "parent_state_root":(hex(x.parent_state_root.as_ref())),
            "post_state_root":(hex(x.post_state_root.as_ref())),
            "ordinary_writes_root":(hex(x.ordinary_writes_root.as_ref()))}),
        );
    }
    fs::write(path, norito::json::to_string(&values)?)?;
    Ok(())
}

/// Independently rooted portable Worlds with a populated scope exclusion. These are
/// negative projection controls and are never presented as certified chain history.
fn witness_exclusions(output: &Path, closing: &WorldStateSnapshotV1) -> Result<()> {
    use iroha_data_model::sumeragi_finality::{
        WorldStateSnapshotEntryV1, world_state_value_hash_v1,
    };
    let excluded = output.join("witness-exclusions");
    fs::create_dir_all(&excluded)?;
    let head: iroha_model_base::state_path::StatePath = "retail_fee_head_tree_v1/Root".parse()?;
    let key = world_state_value_hash_v1(&head)?;
    for (name, field) in [
        ("casting", "world.parliament_attempts"),
        ("fee-head", "world.smart_contract_state"),
        ("lane-state", "world.sumeragi_lanes"),
    ] {
        let mut world = closing.clone();
        if field == "world.sumeragi_lanes" {
            let mut lanes = iroha_data_model::sumeragi_lanes::SumeragiLaneState::default();
            lanes.incarnations = 1;
            world
                .entries
                .iter_mut()
                .find(|r| r.field_id == field)
                .unwrap()
                .value_hash = world_state_value_hash_v1(&lanes)?;
        } else {
            world.entries.push(WorldStateSnapshotEntryV1 {
                field_id: field.to_owned(),
                kind: WorldStateElementKindV1::Table,
                key_hash: Some(key),
                value_hash: Hash::new(b"scope-exclusion"),
            });
            world
                .entries
                .sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
        }
        fs::write(
            excluded.join(format!("{name}.root")),
            hex(world.root()?.as_ref()),
        )?;
        fs::write(
            excluded.join(format!("{name}.nrt")),
            norito::encode_canonical(&world)?,
        )?;
    }
    Ok(())
}

/// Author the opening view with its topology-derived leader and exact available body.
/// Successors attach the CommitQC from the genuinely published parent.
fn fresh_proposal(
    chain: &CertifiedTestChain,
    body: &iroha_sumeragi::availability::AvailableBody,
    out: &Path,
) -> Result<(iroha_sumeragi::availability::AvailableBody, Signers)> {
    use iroha_core::sumeragi::{
        crypto::{BlsCrypto, KeyPairSigner},
        test_chain::fixture_keys,
    };
    use iroha_sumeragi::{
        crypto::{Signer, Verifier},
        message::{Proposal, ProposalMessage, WireMessage},
        topology::Topology,
        types::Signature,
    };

    let view = chain.state().world_view();
    let height = chain.height() + 1;
    let slot = view.consensus_schedule().ready(height)?;
    let config = slot.height_config()?;
    let crypto = BlsCrypto::new();
    for row in &slot.epoch.committee {
        crypto.admit(row.validator.public_key(), &row.proof_of_possession)?;
    }
    let instance = chain.instance();
    let mut history = Vec::new();
    for h in 2..height {
        let parent = chain.committed(h);
        let certificate = parent
            .block()
            .commit_certificate()
            .ok_or("missing prior Core header")?;
        history.push(norito::decode_canonical(certificate.consensus_header())?);
    }
    let topology = Topology::compute(
        &crypto,
        &instance,
        &config.epoch,
        &config.committee,
        height,
        1,
        view.parameters().sumeragi().demotion_window.get(),
        &history,
    );
    let round = topology.round(0);
    let leader = round.leader();
    let set_a: [u32; 3] = round.set_a().try_into()?;
    let mut header = body.header().clone();
    let same_header = header.proposer == leader;
    // The certified worker fixture accepts an original explicit availability proposer.
    // A fresh round additionally requires the topology-derived proposer.
    header.proposer = leader;
    let authorized = if same_header {
        body.clone()
    } else {
        chain.author_payload(header, body.payload().as_slice().to_vec())
    };
    let committee = &slot.epoch.committee;
    let owner = fixture_keys()
        .into_iter()
        .find(|k| k.public_key() == committee[leader as usize].validator.public_key())
        .ok_or("missing scheduled test owner")?;
    let signer = KeyPairSigner::new(&owner)?;
    let mut proposal = Proposal {
        instance,
        height,
        view: 0,
        header: authorized.header().clone(),
        justify: None,
        parent_qc: if height == 2 {
            None
        } else {
            let parent = chain.committed(height - 1);
            Some(norito::decode_canonical(
                parent
                    .block()
                    .commit_certificate()
                    .ok_or("missing parent Cut")?
                    .commit_qc(),
            )?)
        },
        sig: Signature([0; 96]),
    };
    proposal.sig = signer
        .sign(&proposal.signing_preimage(&crypto))
        .map_err(|e| format!("{e:?}"))?;
    let verifier = Verifier::new(&crypto, &instance, &config.epoch.id, &config.committee);
    let carrier = WireMessage::Proposal(Box::new(ProposalMessage {
        proposal: proposal.clone(),
        availability: authorized.availability().clone(),
    }));
    let wire = carrier.encode()?;
    let decoded = WireMessage::decode(&wire, wire.len())?;
    assert_eq!(decoded, carrier);
    verifier
        .verify_proposal_signature(leader, &proposal)
        .map_err(|e| format!("{e:?}"))?;
    let mut changed = proposal.clone();
    changed.sig.0[0] ^= 1;
    assert!(
        verifier
            .verify_proposal_signature(leader, &changed)
            .is_err()
    );
    assert!(
        verifier
            .verify_proposal_signature((leader + 1) % committee.len() as u32, &proposal)
            .is_err()
    );
    let wrong_seat = (leader + 1) % committee.len() as u32;
    let other_owner = fixture_keys()
        .into_iter()
        .find(|k| k.public_key() == committee[wrong_seat as usize].validator.public_key())
        .ok_or("missing control owner")?;
    let mut other = proposal.clone();
    other.sig = KeyPairSigner::new(&other_owner)?
        .sign(&proposal.signing_preimage(&crypto))
        .map_err(|e| format!("{e:?}"))?;
    assert!(
        verifier
            .verify_proposal_signature(wrong_seat, &other)
            .is_ok()
    );
    assert!(verifier.verify_proposal_signature(leader, &other).is_err());
    fs::create_dir_all(out)?;
    fs::write(out.join("message.nrt"), wire)?;
    fs::write(
        out.join("core-header.nrt"),
        norito::encode_canonical(authorized.header())?,
    )?;
    fs::write(
        out.join("availability.nrt"),
        norito::encode_canonical(authorized.availability())?,
    )?;
    fs::write(out.join("payload.nrt"), authorized.payload().as_slice())?;
    fs::write(
        out.join("signing-preimage.bin"),
        proposal.signing_preimage(&crypto),
    )?;
    fs::write(
        out.join("committee.nrt"),
        norito::encode_canonical(committee)?,
    )?;
    fs::write(
        out.join("bad-signature.nrt"),
        WireMessage::Proposal(Box::new(ProposalMessage {
            proposal: changed,
            availability: authorized.availability().clone(),
        }))
        .encode()?,
    )?;
    fs::write(
        out.join("wrong-leader.nrt"),
        WireMessage::Proposal(Box::new(ProposalMessage {
            proposal: other,
            availability: authorized.availability().clone(),
        }))
        .encode()?,
    )?;
    let meta = norito::json!({"height":height,"view":0u64,"leader":leader,"same_certified_header":same_header,"set_a":(set_a.to_vec())});
    fs::write(out.join("manifest.json"), norito::json::to_string(&meta)?)?;
    Ok((authorized, Signers::Selected(set_a)))
}
/// `--refused-block`: height 2 is an ordinary transfer; the follower block at height 3
/// carries one correctly signed transaction of four instructions under a governed
/// limit of three, assembled without admission and signed by the scheduled leader.
/// Its twin over the same parent carries three instructions and commits.
fn refused_block() -> bool {
    env::args().nth(2).as_deref() == Some("--refused-block")
}
fn refused_cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    output: &Path,
) -> Result<()> {
    let installed = tracing::subscriber::set_global_default(Warnings).is_ok();
    assert!(installed, "another subscriber owns the validation log");
    let accounts = keys
        .each_ref()
        .map(|k| AccountId::new(k.public_key().clone()));
    let payer = AssetId::new(id.clone(), accounts[0].clone());
    let transfer = |amount: u32| -> InstructionBox {
        Transfer::asset_quantity(payer.clone(), amount, accounts[1].clone()).into()
    };
    capture_height(
        chain,
        keys,
        id,
        &[vec![transfer(30)]],
        &[1],
        output,
        Round::Fresh,
        10_000,
    )?;
    for (name, count, code) in [("fresh-height-3", 4, 0), ("twin-height-3", 3, 1)] {
        let dir = output.join(name);
        fs::create_dir_all(&dir)?;
        fs::copy(
            output.join("genesis-amx.bare"),
            dir.join("genesis-amx.bare"),
        )?;
        UNCHECKED.store(count == 4, std::sync::atomic::Ordering::Relaxed);
        capture_height(
            chain,
            keys,
            id,
            &[(0..count).map(|_| transfer(1)).collect()],
            &[code],
            &dir,
            Round::Fresh,
            10_000,
        )?;
    }
    UNCHECKED.store(false, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}
/// The next proposal is assembled without admission and only validated.
static UNCHECKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Assemble the proposal from transactions accepted unchecked, recording the
/// refusal the admission check would have returned in `admission.txt`.
fn unchecked_proposal(
    chain: &CertifiedTestChain,
    parent: &SignedBlock,
    transactions: Vec<SignedTransaction>,
    out: &Path,
) -> Result<SignedBlock> {
    use iroha_core::tx::AcceptedTransaction;
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
    use iroha_primitives::time::TimeSource;
    let view = chain.state().world_view();
    let slot = view.consensus_schedule().ready(chain.height() + 1)?;
    let cadence = Duration::from_millis(slot.params.block_time_ms);
    let block_time = transactions
        .iter()
        .map(|tx| tx.creation_time() + Duration::from_millis(1))
        .fold(parent.header().creation_time() + cadence, Duration::max);
    let (_, now) = TimeSource::new_mock(block_time);
    let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::Secp256k1])?;
    let mut admission = String::new();
    for tx in &transactions {
        admission += &match AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::from_secs(1),
            view.parameters().transaction(),
            &policy,
            &now,
        ) {
            Ok(_) => "accepted\n".to_owned(),
            Err(error) => format!("{error:?}\n{error}\n"),
        };
    }
    fs::write(out.join("admission.txt"), admission)?;
    drop(view);
    let accepted: Vec<_> = transactions
        .into_iter()
        .map(|tx| AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(tx)))
        .collect();
    let proposal = payload::assemble(
        chain.state(),
        payload::Assembly {
            parent,
            view: 0,
            cadence,
            proposed_time: Duration::ZERO,
        },
        &accepted,
    )?;
    assert_eq!(proposal.header().creation_time(), block_time);
    Ok(proposal)
}
/// Run the stock validation of the leader-signed source and record its verdict and
/// the reason its block validation logs.
fn refused_validation(
    chain: &mut CertifiedTestChain,
    available: iroha_sumeragi::availability::AvailableBody,
    out: &Path,
) -> Result<()> {
    let warnings = || {
        WARNINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    warnings().clear();
    let outcome = chain.begin_available_proposal(available).map(drop);
    let logged = std::mem::take(&mut *warnings());
    let Err(error) = outcome else {
        return Err("the stock worker executed the refused block".into());
    };
    let reasons: Vec<_> = logged
        .iter()
        .filter(|line| line.contains("block is invalid"))
        .cloned()
        .collect();
    fs::write(
        out.join("validation.txt"),
        format!("{error}\n{}\n", reasons.join("\n")),
    )?;
    fs::write(out.join("validation-log.txt"), logged.join("\n") + "\n")?;
    Ok(())
}
static WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Collects the target and fields of every warning or error event.
struct Warnings;
impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(String);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                use std::fmt::Write;
                let _ = write!(self.0, " {}={value:?}", field.name());
            }
        }
        let mut fields = Fields(event.metadata().target().to_owned());
        event.record(&mut fields);
        WARNINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(fields.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
fn application_at_view_one(
    chain: &CertifiedTestChain,
    parent: &SignedBlock,
    transactions: Vec<SignedTransaction>,
) -> Result<SignedBlock> {
    use iroha_core::tx::AcceptedTransaction;
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
    use iroha_primitives::time::TimeSource;
    let state = chain.state().world_view();
    let slot = state.consensus_schedule().ready(2)?;
    let cadence = Duration::from_millis(slot.params.block_time_ms);
    let payment_time = transactions
        .iter()
        .map(|tx| tx.creation_time() + Duration::from_millis(1))
        .fold(parent.header().creation_time() + cadence, Duration::max);
    let (_, now) = TimeSource::new_mock(payment_time);
    let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519])?;
    let txs = transactions
        .into_iter()
        .map(|tx| {
            AcceptedTransaction::accept_with_time_source(
                tx,
                &chain.network_id(),
                Duration::from_secs(1),
                state.parameters().transaction(),
                &policy,
                &now,
            )
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(payload::assemble(
        chain.state(),
        payload::Assembly {
            parent,
            view: 1,
            cadence,
            proposed_time: Duration::ZERO,
        },
        &txs,
    )?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Round {
    Component,
    Fresh,
    Timeout,
}
impl Round {
    fn ordinary(fresh: bool) -> Self {
        if fresh { Self::Fresh } else { Self::Component }
    }
}
fn registration_cases(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    root: &Path,
) -> Result<()> {
    use iroha_data_model::asset::ASSET_TRANSFER_CONTROL_METADATA_KEY;
    use iroha_primitives::json::Json;
    let [a, b, c, d] = [57u8, 58, 59, 60].map(|s| {
        AccountId::new(
            KeyPair::from_seed(vec![s; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    });
    let reg = |account: &AccountId| -> InstructionBox {
        Register::account(Account::new(account.clone())).into()
    };
    let mut reserved = iroha_model_base::metadata::Metadata::default();
    reserved.insert(
        ASSET_TRANSFER_CONTROL_METADATA_KEY.parse()?,
        Json::new(1u32),
    );
    let forbidden: InstructionBox =
        Register::account(Account::new(d.clone()).with_metadata(reserved)).into();
    for (name, instructions, codes) in [
        ("register", vec![vec![reg(&a)]], vec![1]),
        (
            "repeat-and-create",
            vec![vec![reg(&a)], vec![reg(&b)]],
            vec![131, 1],
        ),
        (
            "atomic-rollback",
            vec![vec![reg(&c), reg(&a)], vec![reg(&c)]],
            vec![131, 1],
        ),
        ("reserved-metadata", vec![vec![forbidden]], vec![132]),
    ] {
        let out = root.join(name);
        fs::create_dir_all(&out)?;
        fs::copy(root.join("genesis-amx.bare"), out.join("genesis-amx.bare"))?;
        capture_height(
            chain,
            keys,
            id,
            &instructions,
            &codes,
            &out,
            Round::Fresh,
            100_000,
        )?;
    }
    Ok(())
}

fn capture_height(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    instructions: &[Vec<InstructionBox>],
    expected_codes: &[u8],
    output: &Path,
    round: Round,
    fee_cap: u32,
) -> Result<()> {
    capture_assets(
        chain,
        keys,
        id,
        id,
        instructions.iter().map(|batch| (&keys[0], batch)),
        expected_codes,
        output,
        round,
        fee_cap,
    )
}

fn capture_assets<'a>(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    fee_id: &AssetDefinitionId,
    batches: impl ExactSizeIterator<Item = (&'a KeyPair, &'a Vec<InstructionBox>)>,
    expected_codes: &[u8],
    output: &Path,
    round: Round,
    fee_cap: u32,
) -> Result<()> {
    let transactions = batches.map(|(signer, instructions)| {
        (
            signer,
            Executable::Instructions(instructions.clone().into()),
            None,
        )
    });
    capture_executables(
        chain,
        keys,
        id,
        fee_id,
        transactions,
        expected_codes,
        output,
        round,
        fee_cap,
    )
}

fn capture_executables<'a>(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    fee_id: &AssetDefinitionId,
    batches: impl ExactSizeIterator<Item = (&'a KeyPair, Executable, Option<std::num::NonZeroU64>)>,
    expected_codes: &[u8],
    output: &Path,
    round: Round,
    fee_cap: u32,
) -> Result<()> {
    fs::create_dir_all(output)?;
    let state = chain.state().clone();
    let parent = chain.committed(chain.height());
    let height = parent.height() + 1;
    let refused = UNCHECKED.load(std::sync::atomic::Ordering::Relaxed);
    let accounts = keys
        .each_ref()
        .map(|key| AccountId::new(key.public_key().clone()));
    let assets = accounts
        .each_ref()
        .map(|a| AssetId::new(id.clone(), a.clone()));
    let genesis = chain.genesis().canonical_wire()?.into_vec();
    fs::write(output.join("genesis.wire"), genesis)?;
    fs::write(
        output.join("parent.wire"),
        parent.block().canonical_wire()?.into_vec(),
    )?;
    let pre = scan_applied(&state)?;
    let opening = WorldStateSnapshotV1::decode_bounded_canonical(&pre)?;
    let before = opening.root()?;
    fs::write(output.join("opening.nrt"), pre)?;
    save_schedule(&state, &opening, &output.join("consensus-schedule.bare"))?;
    let view = state.world_view();
    let inc = view
        .axt_asset_incarnations()
        .get(id)
        .ok_or("missing selected asset incarnation")?;
    fs::write(
        output.join("asset-incarnation.bare"),
        norito::codec::encode_adaptive(inc),
    )?;
    if fee_id != id {
        let fee_inc = view
            .axt_asset_incarnations()
            .get(fee_id)
            .ok_or("missing fee asset incarnation")?;
        fs::write(
            output.join("fee-asset-incarnation.bare"),
            norito::codec::encode_adaptive(fee_inc),
        )?;
    }
    let nexus = state.nexus_snapshot();
    fs::write(
        output.join("lane-catalog.bare"),
        norito::codec::encode_adaptive(&nexus.lane_catalog.consensus_projection()),
    )?;
    let primary = nexus
        .lane_catalog
        .lanes()
        .first()
        .ok_or("missing primary lane")?;
    fs::write(
        output.join("lane-config.bare"),
        norito::codec::encode_adaptive(&primary.consensus_projection()),
    )?;
    let lanes = view.sumeragi_lanes();
    fs::write(
        output.join("lane-state.bare"),
        norito::codec::encode_adaptive(lanes),
    )?;
    fs::write(
        output.join("lane-state.nrt"),
        norito::encode_canonical(lanes)?,
    )?;
    let holdings: Vec<_> = assets
        .iter()
        .map(|a| view.assets().get(a).map(|v| v.0.to_string()))
        .collect();
    let original_slots = view.consensus_schedule().entries().to_vec();
    let params = view.parameters();
    if height == 2 {
        application::controls(output, &opening, params)?;
    }
    let policy = RootFeePolicy::from_parameters(params)?.ok_or("missing governed fee policy")?;
    assert_eq!(&policy.fee_asset_id, fee_id);
    fs::write(
        output.join("parameters.bare"),
        norito::codec::encode_adaptive(params),
    )?;
    let def = view.asset_definition(&id)?;
    let fee_def = view.asset_definition(fee_id)?;
    fs::write(
        output.join("definition.bare"),
        norito::codec::encode_adaptive(&def),
    )?;
    fs::write(
        output.join("fee-definition.bare"),
        norito::codec::encode_adaptive(&fee_def),
    )?;
    let fee_holdings: Vec<_> = accounts
        .iter()
        .map(|owner| {
            view.assets()
                .get(&AssetId::new(fee_id.clone(), owner.clone()))
                .map(|v| v.0.to_string())
        })
        .collect();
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
    let account_rows: Vec<_> = keys.iter().zip(&holdings).map(|(key, balance)| {
        norito::json!({"key": (hex(key.public_key().to_bytes().1)), "balance": (balance.clone())})
    }).collect();
    let json = norito::json!({
        "parent_height": (parent.height()), "parent_hash": (hex(&parent.core_hash().0)),
        "parent_result": (hex(&parent.result().0)), "definition": (hex(&id.aid_bytes())),
        "max_scale": (def.spec().scale().unwrap_or(28)), "accounts": account_rows,
    });
    fs::write(output.join("opening.json"), norito::json::to_string(&json)?)?;
    fs::write(
        output.join("fee-holdings.json"),
        norito::json::to_string(&fee_holdings)?,
    )?;
    let created = parent.block().header().creation_time() + Duration::from_millis(1);
    let mut transactions = Vec::new();
    let batch_count = batches.len();
    assert_eq!(batch_count, expected_codes.len());
    for (signer, executable, gas) in batches {
        let review = contract_state::argument_review(&executable)?;
        let mut tx = TransactionBuilder::new(
            chain.network_id(),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit {
                    kind: FeeChargeKind::Nexus,
                    asset_definition_id: fee_id.clone(),
                    max_amount: fee_cap.into(),
                }],
                gas,
            ),
        )
        .with_executable(executable);
        if let Some(review) = review {
            tx = tx.with_metadata(review);
        }
        tx.set_creation_time(created);
        tx.set_ttl(Duration::from_secs(60));
        let signed = tx.sign(signer.private_key());
        signed.verify_signature()?;
        transactions.push(signed);
    }
    let view_one = round == Round::Timeout;
    let proposal = if view_one {
        application_at_view_one(chain, parent.block(), transactions)?
    } else if refused {
        unchecked_proposal(chain, parent.block(), transactions, output)?
    } else {
        chain.proposal(None, transactions)
    };
    fs::write(output.join("block.nrt"), payload::encode(&proposal)?)?;
    if !view_one && !refused {
        for (name, features, reason) in [
            ("wrong-da-policy", false, "Some(DaProofPolicyMismatch)"),
            (
                "wrong-confidential-features",
                true,
                "Some(ConfidentialFeatureDigestMismatch)",
            ),
        ] {
            let mut changed = proposal.clone();
            let mut hdr = changed.header();
            if features {
                hdr.set_confidential_features(None);
            } else {
                hdr.set_da_proof_policies_hash(None);
            }
            changed.replace_header_for_testing(hdr);
            fs::write(
                output.join(format!("{name}.nrt")),
                payload::encode(&changed)?,
            )?;
            match chain.begin_proposal(changed, Default::default()) {
                Ok(_) => return Err(format!("stock worker accepted {name}").into()),
                Err(e) => {
                    assert!(
                        e.ends_with(reason)
                            || (height > 2
                                && e.ends_with("Ok(Some(Invalid)); native rejection: None")),
                        "unexpected rejection for {name}: {e}"
                    );
                    fs::write(output.join(format!("{name}.txt")), e)?;
                }
            }
        }
    }
    if height >= 3 && !refused {
        application::parent_services(output, chain, &proposal)?;
    }
    let fresh_result = if height == 2 && round == Round::Component {
        let (mut fresh_chain, _, _) = configured_chain(&accounts, 10_000)?;
        assert_eq!(fresh_chain.network_id(), chain.network_id());
        let base = fresh_chain.author_proposal(proposal.clone(), Default::default());
        let (genuine, signers) =
            fresh_proposal(&fresh_chain, &base, &output.join("fresh-proposal"))?;
        let mut pending = fresh_chain.begin_available_proposal(genuine)?;
        let result = pending.result();
        fs::write(output.join("fresh-proposal/result.bin"), result.0)?;
        // The initial topology votes with seats 1, 2, and 3. Capture the stock
        // Kura block after its real publisher commits that exact certificate.
        let published = pending.publish(signers)?;
        fs::write(
            output.join("fresh-proposal/certified.wire"),
            published.block().canonical_wire()?.into_vec(),
        )?;
        drop(pending);
        capture_successors(&mut fresh_chain, keys, id, output, true)?;
        Some(result)
    } else {
        None
    };
    let available = chain.author_proposal(proposal, Default::default());
    let (available, signers) = if view_one {
        // The stock authoring shortcut sets an origin of zero. A view-one
        // application must refuse under that original, and pass under its TC.
        match chain.begin_available_proposal(available.clone()) {
            Err(e) if e.contains("Ok(Some(Invalid))") => {
                fs::write(output.join("wrong-core-origin.txt"), e)?
            }
            Err(e) => {
                return Err(
                    format!("wrong-origin control did not complete its native check: {e}").into(),
                );
            }
            Ok(_) => {
                return Err("stock executed an original with a different application view".into());
            }
        }
        fs::write(
            output.join("wrong-core-origin.nrt"),
            norito::encode_canonical(available.header())?,
        )?;
        view_change::first(chain, &available, &output.join("fresh-proposal"))?
    } else if round == Round::Fresh {
        fresh_proposal(chain, &available, &output.join("fresh-proposal"))?
    } else {
        (available, Signers::Quorum)
    };
    let original_header = norito::encode_canonical(available.header())?;
    let original_availability = norito::encode_canonical(available.availability())?;
    fs::write(output.join("core-header.nrt"), &original_header)?;
    fs::write(output.join("availability.nrt"), &original_availability)?;
    if refused {
        return refused_validation(chain, available, output);
    }
    let mut pending = chain.begin_available_proposal(available)?;
    if let Some(original) = fresh_result {
        assert_eq!(original, pending.result());
    }
    let dest = output.to_owned();
    pending.inspect(move |p| {
        p.witness.fastpq_originals_for_testing(
            |entries| {
                for (i, entry) in entries.iter().enumerate() {
                    fs::write(
                        dest.join(format!("fastpq-entry-{i}.nrt")),
                        norito::encode_canonical(entry).unwrap(),
                    )
                    .unwrap();
                }
            },
            |leaf, effects| {
                let i = leaf.statement_index;
                assert_eq!(
                    iroha_data_model::fastpq::execution_effects_digest_v1(effects)
                        .unwrap()
                        .as_ref(),
                    &leaf.effects_digest
                );
                fs::write(
                    dest.join(format!("fastpq-statement-{i}.nrt")),
                    norito::encode_canonical(leaf).unwrap(),
                )
                .unwrap();
                fs::write(
                    dest.join(format!("fastpq-effects-{i}.nrt")),
                    norito::encode_canonical(effects).unwrap(),
                )
                .unwrap();
                fs::write(
                    dest.join(format!("fastpq-effects-{i}.txt")),
                    format!("{effects:#?}"),
                )
                .unwrap();
            },
        )
    })??;
    let (event_root, event_count, event_wire, witness_wire, executed_wire) =
        pending.inspect(|p| {
            let events = p.state.execution_events_for_testing();
            let root = event_commitment(events)
                .unwrap()
                .map(|r| hex(r.root().as_ref()));
            (
                root,
                events.len(),
                norito::encode_canonical(&events.to_vec()).unwrap(),
                norito::encode_canonical(p.witness.wire()).unwrap(),
                p.block.as_ref().canonical_wire().unwrap().into_vec(),
            )
        })?;
    let committed = pending.publish(signers)?;
    let certificate = committed
        .block()
        .commit_certificate()
        .ok_or("missing committed certificate")?;
    assert_eq!(certificate.consensus_header(), original_header.as_slice());
    assert_eq!(certificate.availability(), original_availability.as_slice());
    drop(pending);
    if height == 3 {
        let pure = output.join("schedule-parameter-lag");
        parameter_lag(&pure, &original_slots, &committed.commitment().schedule)?;
        fs::copy(output.join("parameters.bare"), pure.join("parameters.bare"))?;
    }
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
    assert_eq!(x.executed_block_wire_len, executed_wire.len() as u64);
    assert_eq!(x.executed_block_wire_hash, Hash::new(&executed_wire));
    if height == 2 {
        witness_cases(
            &output.join("witness-cases.json"),
            &executed_wire,
            WorldStateTransition {
                parent_world_state_root: x.parent_world_state_root,
                world_state_root: x.world_state_root,
                event_commitment: x.event_commitment,
            },
        )?;
    }
    fs::write(output.join("executed.wire"), executed_wire)?;
    let witness: ExecWitness = norito::decode_canonical(&witness_wire)?;
    let kv = |values: &[ExecKv]| {
        values
            .iter()
            .map(|row| norito::json!({"key": (hex(&row.key)), "value": (hex(&row.value))}))
            .collect::<Vec<_>>()
    };
    let pairs = norito::json!({"reads": (kv(&witness.reads)), "writes": (kv(&witness.writes))});
    fs::write(
        output.join("witness.json"),
        norito::json::to_string(&pairs)?,
    )?;
    fs::write(output.join("witness.nrt"), witness_wire)?;
    let inputs = x
        .transaction_input_commitment
        .ok_or("missing certified input tree")?;
    let outputs = x
        .transaction_output_commitment
        .ok_or("missing certified output tree")?;
    let mut input_hashes = Vec::new();
    for (index, entry) in committed.block().network_entrypoints().enumerate() {
        input_hashes.push(hex(entry.hash().as_ref()));
        fs::write(
            output.join(format!("input-{index}.bare")),
            norito::codec::encode_adaptive(entry),
        )?;
    }
    let mut output_hashes = Vec::new();
    for (index, row) in committed.block().execution_outputs().iter().enumerate() {
        let bare = norito::codec::encode_adaptive(row);
        let hash = HashOf::new(row);
        assert_eq!(Hash::from(hash), Hash::new(&bare));
        output_hashes.push(hex(hash.as_ref()));
        fs::write(output.join(format!("output-{index}.bare")), bare)?;
    }
    assert_eq!(input_hashes.len() as u64, inputs.leaf_count().get());
    assert_eq!(output_hashes.len() as u64, outputs.leaf_count().get());
    let commitment = norito::json!({
        "parent_state_root": (hex(x.parent_state_root.as_ref())),
        "post_state_root": (hex(x.post_state_root.as_ref())),
        "ordinary_writes_root": (hex(x.ordinary_writes_root.as_ref())),
        "executed_wire_len": (x.executed_block_wire_len),
        "executed_wire_hash": (hex(x.executed_block_wire_hash.as_ref())),
        "input_root": (hex(inputs.root().as_ref())), "input_hashes": input_hashes,
        "output_root": (hex(outputs.root().as_ref())), "output_hashes": output_hashes,
    });
    fs::write(
        output.join("execution.json"),
        norito::json::to_string(&commitment)?,
    )?;
    let mut decisions = Vec::new();
    let mut fees = Vec::new();
    for index in 0..batch_count {
        let (_, row) = committed
            .block()
            .network_execution_output_at(index.try_into()?)
            .ok_or("missing network output")?;
        let result = row.result();
        let code = match result.as_ref() {
            Ok(_) => 1,
            Err(rejection) if contract_state::recorded() => {
                contract_state::recorded_decision(output, height, index, rejection)?
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                            reason,
                        ),
                    ),
                ),
            )) if &**reason == "insufficient fee custody balance" => 130,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Repetition(error),
                    ),
                ),
            )) if *error.instruction() == iroha_data_model::isi::InstructionType::Register
                && matches!(error.id, iroha_data_model::id::IdBox::AccountId(_)) =>
            {
                131
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason == "account registration cannot seed reserved native metadata" => 132,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Math(
                            iroha_data_model::isi::error::MathError::NotEnoughQuantity,
                        ),
                    ),
                ),
            )) => 0,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                            reason,
                        ),
                    ),
                ),
            )) if &**reason == "asset transfer amount must be non-zero" => 143,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Find(
                            iroha_data_model::query::error::FindError::Asset(_),
                        ),
                    ),
                ),
            )) => 144,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                            reason,
                        ),
                    ),
                ),
            )) if &**reason == "asset mint amount must be non-zero" => 145,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Mintability(
                            iroha_data_model::isi::error::MintabilityError::MintUnmintable,
                        ),
                    ),
                ),
            )) => 146,
            Err(iri) if account_metadata::foreign(iri) => 133,
            Err(iri) if account_metadata::native_key(iri) => 134,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason
                == "Can't transfer asset: source asset owner must sign the transaction" =>
            {
                142
            }
            Err(iri) if account_metadata::removal_denied(iri) => 135,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason
                == "Can't mint an asset without owning its definition or an exact mint permission" =>
            {
                137
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason == "authority cannot burn this resource" => 138,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Repetition(error),
                    ),
                ),
            )) if *error.instruction() == iroha_data_model::isi::InstructionType::Grant
                && matches!(error.id, iroha_data_model::id::IdBox::Permission(_)) =>
            {
                139
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Find(
                            iroha_data_model::query::error::FindError::Permission(_),
                        ),
                    ),
                ),
            )) => 140,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Repetition(error),
                    ),
                ),
            )) if *error.instruction() == iroha_data_model::isi::InstructionType::Grant
                && matches!(error.id, iroha_data_model::id::IdBox::RoleId(_)) =>
            {
                147
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Find(
                            iroha_data_model::query::error::FindError::Role(_),
                        ),
                    ),
                ),
            )) => 148,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason == "authority cannot grant or revoke a role it does not hold" => 149,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason == "authority cannot modify a role it does not hold" => 150,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Repetition(error),
                    ),
                ),
            )) if *error.instruction() == iroha_data_model::isi::InstructionType::Register
                && matches!(error.id, iroha_data_model::id::IdBox::RoleId(_)) =>
            {
                152
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Find(
                            iroha_data_model::query::error::FindError::Account(_),
                        ),
                    ),
                ),
            )) => 157,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if matches!(
                &**reason,
                "Can't register role"
                    | "Can't unregister role"
                    | "reserved multisig role names may not be registered"
            ) || reason.starts_with("Can't seed role with permission ") =>
            {
                match &**reason {
                    "Can't register role" => 153,
                    "Can't unregister role" => 154,
                    "reserved multisig role names may not be registered" => 155,
                    "Can't seed role with permission `CanModifyAccountMetadata`" => 156,
                    "Can't seed role with permission `CanManageRoles`" => 158,
                    "Can't seed role with permission `CanTransferAsset`" => 159,
                    "Can't seed role with permission `CanTransferAssetWithDefinition`" => 160,
                    "Can't seed role with permission `CanMintAssetToAccount`" => 161,
                    "Can't seed role with permission `CanMintAssetWithDefinition`" => 162,
                    "Can't seed role with permission `CanBurnAsset`" => 163,
                    "Can't seed role with permission `CanBurnAssetWithDefinition`" => 164,
                    other => return Err(format!("unexpected role rejection: {other}").into()),
                }
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if reason.contains("CanTransferAsset")
                && reason.contains("Invalid permission payload") =>
            {
                169
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason
                == "CanGrantSmartContractCodeManagement is only granted or revoked in genesis" =>
            {
                165
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason
                == "granting or revoking CanManageSmartContractCode requires CanGrantSmartContractCodeManagement" =>
            {
                166
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if &**reason
                == "AMX debit approval requires a direct owner-issued account permission" =>
            {
                167
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if matches!(
                &**reason,
                "authority cannot grant or revoke role permission `CanModifyAccountMetadata`"
                    | "authority cannot grant or revoke role permission `CanTransferAsset`"
                    | "authority cannot grant or revoke role permission `CanRegisterDomain`"
                    | "authority cannot grant or revoke role permission `CanMintAssetWithDefinition`"
            ) =>
            {
                151
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason),
                ),
            )) if matches!(
                &**reason,
                "authority cannot grant or revoke permission `CanModifyAccountMetadata`"
                    | "authority cannot grant or revoke permission `CanMintAssetToAccount`"
                    | "authority cannot grant or revoke permission `CanMintAssetWithDefinition`"
                    | "authority cannot grant or revoke permission `CanBurnAsset`"
                    | "authority cannot grant or revoke permission `CanBurnAssetWithDefinition`"
                    | "authority cannot grant or revoke permission `CanTransferAsset`"
                    | "authority cannot grant or revoke permission `CanTransferAssetWithDefinition`"
            ) =>
            {
                141
            }
            Err(iri) if account_metadata::missing_key(iri) => 136,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::IvmFault(fault),
                ),
            )) if contract_state::typed() => contract_state::capture_fault(output, fault)?,
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::IvmFault(fault),
                ),
            )) if contract_state::expected_fault(fault)? => contract_state::fault_code(),
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                            reason,
                        ),
                    ),
                ),
            )) if &**reason
                == "authority is not permitted to manage contract alias `state_probe::universal`" =>
            {
                181
            }
            Err(iroha_data_model::block::execution_output::TransactionRejectionRef::Baseline(
                iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(
                            iroha_data_model::isi::error::InvalidParameterError::SmartContract(
                                reason,
                            ),
                        ),
                    ),
                ),
            )) if contract_state::refusal_message().as_deref() == Some(reason.as_str()) => 186,
            other => {
                return Err(
                    format!("unexpected certified result at {height}/{index}: {other:?}").into(),
                );
            }
        };
        if let Some(receipt) = result.nexus_fee_receipt() {
            let input = committed
                .block()
                .network_entrypoint_at(index)
                .ok_or("missing receipt input")?;
            receipt.validate_for_network_input(input, height)?;
            fs::write(
                output.join(format!("gas-{index}.txt")),
                receipt.schedule.gas_used.to_string(),
            )?;
            fs::write(
                output.join(format!("receipt-{index}.bare")),
                norito::codec::encode_adaptive(receipt),
            )?;
        }
        contract_state::record_code(output, index, code)?;
        decisions.push(code);
        fees.push(
            result
                .nexus_fee_receipt()
                .map(|receipt| receipt.fee_amount.to_string()),
        );
    }
    // An artifact-shape or edge capture records the committed decisions instead.
    if !contract_state::recorded() {
        assert_eq!(decisions, expected_codes);
    }
    let cut = state.with_native_resource_names_snapshot_v1(
        &committed,
        &accounts[0],
        &state.ivm_execution_budget(),
        |s, _, _, _| norito::encode_canonical(s).map_err(|e| e.to_string()),
    )?;
    let closing = WorldStateSnapshotV1::decode_bounded_canonical(&cut)?;
    assert_eq!(x.world_state_root, closing.root()?);
    if height == 2 {
        witness_exclusions(output, &closing)?;
    }
    save_schedule(
        &state,
        &closing,
        &output.join("closing-consensus-schedule.bare"),
    )?;
    let applied = scan_applied(&state)?;
    let applied_snapshot = WorldStateSnapshotV1::decode_bounded_canonical(&applied)?;
    fs::write(output.join("closing.nrt"), cut)?;
    fs::write(output.join("applied.nrt"), applied)?;
    let original_events: Vec<iroha_data_model::events::EventBox> =
        norito::decode_canonical(&event_wire)?;
    let mut leaves = Vec::with_capacity(original_events.len());
    for (index, event) in original_events.iter().enumerate() {
        let bare = norito::codec::encode_adaptive(event);
        let leaf = HashOf::new(event);
        assert_eq!(Hash::from(leaf), Hash::new(&bare));
        fs::write(output.join(format!("event-{index}.bare")), bare)?;
        leaves.push(norito::json!({"hash": (hex(leaf.as_ref())), "event": (format!("{event:?}"))}));
    }
    fs::write(
        output.join("event-leaves.json"),
        norito::json::to_string(&leaves)?,
    )?;
    fs::write(output.join("events.nrt"), event_wire)?;
    fs::write(
        output.join(format!("{height}.wire")),
        committed.block().canonical_wire()?.into_vec(),
    )?;
    let opening_rows = rows(&opening);
    let closing_rows = rows(&closing);
    let applied_rows = rows(&applied_snapshot);
    let publication_changes = changes(&closing_rows, &applied_rows);
    let publication_count = publication_changes.len();
    let meta = norito::json!({
        "case": "certified_transfer",
        "height": height,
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
        "decisions": decisions,
        "fees": fees,
        "execution_changes": (changes(&opening_rows, &closing_rows)),
        "publication_changes": publication_changes,
    });
    fs::write(
        output.join("manifest.json"),
        norito::json::to_string(&meta)?,
    )?;
    println!(
        "Verified certified execution at height {height}, {event_count} events and {publication_count} publication writes"
    );
    Ok(())
}
