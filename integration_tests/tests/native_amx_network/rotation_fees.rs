//! Actual rotation fee history, complete authenticated balances and burn accounting.
//!
//! Global staking custody remains owned by the ceremony's specialized receipts.
//! This audit authenticates every fee and complete final fee inventory, reconciles
//! supply, and reconstructs each bank's exact fee-account and principal balances.

use super::*;
use iroha::collections::{Collection, ListQuery};
use iroha_data_model::{
    asset::{Asset, AssetValue},
    block::consensus::NexusFeeSettlementV1,
    isi::{
        Burn, BurnBox, Mint, MintBox, TransferBox,
        sumeragi_amx::{PrepareAmxV1, RelayGlobalAmxHandoffV1, SettleAmxV1},
    },
    nexus::FeeDebitSource,
    query::asset::FindAssetDefinitionById,
    sumeragi::epoch::ValidatorEpochContextV1,
    sumeragi_finality::{VerifiedSumeragiBlock, authenticate_signed_genesis_v1},
    transaction::{Executable, FeeChargeKind, TransactionEntrypoint},
};
use std::collections::BTreeMap;

type Balances = BTreeMap<AssetId, Quantity>;

// The delayed bank has genesis, one approval, the original Prepare, two funding
// transfers, three authenticated handoffs, the original Settle and one paid
// rejection. Each signed carrier can add at most one block; no other bank work
// is authorized by this scenario. The healthy bank requires fewer carriers.
pub(super) const MAX_BANK_HISTORY_HEIGHT: u64 = 1 + 1 + 1 + 2 + 3 + 1 + 1;

fn mint(instruction: &InstructionBox) -> Option<&Mint<Quantity, Asset>> {
    instruction
        .as_any()
        .downcast_ref::<Mint<Quantity, Asset>>()
        .or_else(|| match instruction.as_any().downcast_ref::<MintBox>() {
            Some(MintBox::Asset(value)) => Some(value),
            _ => None,
        })
}

fn burn(instruction: &InstructionBox) -> Option<&Burn<Quantity, Asset>> {
    instruction
        .as_any()
        .downcast_ref::<Burn<Quantity, Asset>>()
        .or_else(|| match instruction.as_any().downcast_ref::<BurnBox>() {
            Some(BurnBox::Asset(value)) => Some(value),
            _ => None,
        })
}

fn transfer(instruction: &InstructionBox) -> Option<&Transfer<Asset, Quantity, Account>> {
    instruction
        .as_any()
        .downcast_ref::<Transfer<Asset, Quantity, Account>>()
        .or_else(
            || match instruction.as_any().downcast_ref::<TransferBox>() {
                Some(TransferBox::Asset(value)) => Some(value),
                _ => None,
            },
        )
}

fn add(balances: &mut Balances, asset: AssetId, amount: &Quantity) -> Result<()> {
    let value = balances.entry(asset).or_insert_with(Quantity::zero);
    *value = value.checked_add(amount)?;
    Ok(())
}

fn subtract(balances: &mut Balances, asset: &AssetId, amount: &Quantity) -> Result<()> {
    let value = balances
        .get_mut(asset)
        .ok_or_else(|| eyre!("fee history debits an unfunded exact bucket"))?;
    *value = value.checked_sub(amount)?;
    Ok(())
}

fn move_funding(balances: &mut Balances, value: &Transfer<Asset, Quantity, Account>) -> Result<()> {
    let destination = AssetId::with_scope(
        value.source.definition().clone(),
        value.destination.clone(),
        *value.source.scope(),
    );
    // Calculate both results before publishing either side, including self-transfer.
    let mut next = balances.clone();
    subtract(&mut next, &value.source, &value.object)?;
    add(&mut next, destination, &value.object)?;
    *balances = next;
    Ok(())
}

fn refuse_supply_mutation(instructions: &[InstructionBox]) -> Result<()> {
    for instruction in instructions {
        ensure!(
            mint(instruction).is_none() && burn(instruction).is_none(),
            "rotation workload must not mint or explicitly burn any asset after genesis"
        );
    }
    Ok(())
}

fn genesis_funding(root: &amx::Root) -> Result<(Quantity, Balances)> {
    let selected = authenticate_signed_genesis_v1(&root.genesis_wire, &root.pins)?;
    let mut supply = Quantity::zero();
    let mut balances = Balances::new();
    for signed in selected.block().external_transactions() {
        let Executable::Instructions(instructions) = signed.instructions() else {
            return Err(eyre!(
                "rotation genesis funding must use explicit original instructions"
            ));
        };
        for instruction in instructions {
            if let Some(value) = mint(instruction)
                .filter(|value| value.destination.definition() == &amx::fee_asset())
            {
                supply = supply.checked_add(&value.object)?;
                add(&mut balances, value.destination.clone(), &value.object)?;
            }
            ensure!(
                burn(instruction)
                    .is_none_or(|value| value.destination.definition() != &amx::fee_asset()),
                "unexpected fee-asset burn in rotation genesis"
            );
            // Bank genesis is a direct monetary fixture. Global staking may move
            // balances internally, but cannot change the sum of the signed mints.
            if root.index != 0
                && let Some(value) = transfer(instruction)
                    .filter(|value| value.source.definition() == &amx::fee_asset())
            {
                move_funding(&mut balances, value)?;
            }
        }
    }
    ensure!(!supply.is_zero(), "signed original fee funding is absent");
    Ok((supply, balances))
}

// Require the exact independently authenticated successful carriers and the
// separately funded rejection once each, including after the last cold restart.
fn consume_phase(expected: &mut &[amx::CarrierReceipt], actual: amx::CarrierReceipt) -> Result<()> {
    ensure!(
        expected.first() == Some(&actual),
        "unexpected, duplicate or substituted AMX carrier at the final rotation cut"
    );
    *expected = &expected[1..];
    Ok(())
}

fn paid_rejections(bank: Option<usize>, replay: &amx::CarrierReceipt) -> &[amx::CarrierReceipt] {
    match bank {
        Some(1) => std::slice::from_ref(replay),
        _ => &[],
    }
}

// The banks imported these exact Global results. Each first successor must extend
// the same boundary under its complete ordered authority, including the beacon.
fn consume_global_handoff(
    expected: &mut &[evidence::BoundaryId],
    actual: evidence::BoundaryId,
    successor: u64,
    authorized: &ValidatorEpochContextV1,
    active: &ValidatorEpochContextV1,
) -> Result<()> {
    let height = match expected.len() {
        3 => SELECTION + 1,
        2 => TARGET_FIRST,
        1 => ROTATION_HISTORY_BOUND,
        _ => return Err(eyre!("unexpected Global handoff count")),
    };
    ensure!(
        successor == height && expected.first() == Some(&actual) && authorized == active,
        "paid Global successor differs from the original bank handoff or its complete authority"
    );
    *expected = &expected[1..];
    Ok(())
}

fn verify_principal(bank: usize, supply: &Quantity, balances: &Balances) -> Result<()> {
    let moved = amx::LEG_AMOUNTS[bank];
    let expected = [(bank, amx::PRINCIPAL - moved), (1 - bank, moved)].map(|(owner, amount)| {
        let asset = AssetId::with_scope(
            amx::currency(bank),
            amx::account(&amx::payer(owner)),
            AssetBalanceScope::Dataspace(amx::DATASPACES[bank]),
        );
        (asset, Quantity::from(amount))
    });
    ensure!(
        supply == &Quantity::from(amx::PRINCIPAL) && balances == &Balances::from(expected),
        "the final rotation cut must conserve principal with exactly one transfer and no residual custody"
    );
    Ok(())
}

pub(super) fn audit(
    root: &amx::Root,
    height: u64,
    runtime: &tokio::runtime::Runtime,
    rotation: &RotationReceipts,
    handoffs: &evidence::BankHandoffs,
    boundaries: &[evidence::BoundaryId; 3],
    workload: &rotation_payments::CustomerWorkload,
) -> Result<()> {
    let maximum = if root.index == 0 {
        ROTATION_HISTORY_BOUND
    } else {
        MAX_BANK_HISTORY_HEIGHT
    };
    ensure!(
        (2..=maximum).contains(&height),
        "fee history exceeds its actual workload bound"
    );
    let (initial_supply, mut bank_balances) = genesis_funding(root)?;
    let bank = root.index.checked_sub(1);
    let receipts = &rotation.settled;
    let mut rejected = paid_rejections(bank, &rotation.rejected_replay);
    let mut global_handoffs = if bank.is_none() {
        boundaries.as_slice()
    } else {
        &[]
    };
    let mut prepare = bank.map_or(&[][..], |bank| receipts.preparations[bank].as_slice());
    let mut settle = bank.map_or(&[][..], |bank| receipts.deliveries[bank].as_slice());
    let mut handoff = bank.map_or(&[][..], |bank| handoffs[bank].as_slice());
    ensure!(
        bank.is_none() || (!prepare.is_empty() && !settle.is_empty()),
        "the recovered bank lacks original AMX receipts"
    );
    runtime.block_on(async {
        // Quiescence counts committed blocks; the cut is served from applied State,
        // which a loaded node may still be finishing for the last block. Wait, within
        // a finite bound, for the exact quiescent height; a newer cut is a failure.
        let cut = amx::fees::world_cut(root, height).await?;
        let observed = cut.attestation.body.finality_proof.block_header.height().get();
        ensure!(observed == height,
            "rotation fee audit must retain its exact quiescent cut: expected {height}, observed {observed}");
        // Read both definition preimages under one fixed deadline, next to
        // the cut. Only the certified table below authenticates these values.
        let client = root.client(&amx::genesis_key(root.index));
        let deadline = tokio::time::Instant::now() + amx::FINALITY_READ_BOUND;
        let reader = client.with_request_deadline(deadline.into_std())?;
        let definition = amx::fees::read_definition_until(deadline, || {
            reader.account_client().query_single(FindAssetDefinitionById::new(amx::fee_asset()))
        }).await?;
        let principal = if let Some(bank) = bank {
            Some(amx::fees::read_definition_until(deadline, || {
                reader.account_client().query_single(FindAssetDefinitionById::new(amx::currency(bank)))
            }).await?)
        } else {
            None
        };
        let mut verifier = root.verifier()?;
        let mut burned = Quantity::zero();
        let mut charged_carriers = 0_u64;
        let mut tip: Option<VerifiedSumeragiBlock> = None;
        for next in verifier.authenticated_height().unwrap_or(0) + 1..=height {
            let proof = if next == height {
                cut.attestation.body.finality_proof.clone()
            } else {
                amx::finality_proof(root.client(&amx::genesis_key(root.index)).client(), next, root.scope).await?
            };
            let block = verifier.verify(&proof)?;
            if bank.is_none() && [SELECTION + 1, TARGET_FIRST, ROTATION_HISTORY_BOUND].contains(&next) {
                let parent = tip.as_ref().ok_or_else(|| eyre!("Global successor lacks its boundary"))?;
                let boundary = parent.commitment().schedule.boundary.as_ref()
                    .ok_or_else(|| eyre!("Global paid successor follows no epoch boundary"))?;
                let certificate = parent.block().commit_certificate()
                    .ok_or_else(|| eyre!("missing Global boundary certificate"))?;
                workload.verify_original_payment(&block)?;
                consume_global_handoff(
                    &mut global_handoffs,
                    evidence::BoundaryId::new(certificate.consensus_header(), certificate.result_preimage()),
                    block.height(),
                    &boundary.next,
                    &block.commitment().schedule.current,
                )?;
            }
            if next > 1 {
                for (index, input) in block.block().network_entrypoints().enumerate() {
                    let TransactionEntrypoint::External(signed) = input else {
                        return Err(eyre!("rotation fee audit encountered an unexpected network input"));
                    };
                    let Executable::Instructions(instructions) = signed.instructions() else {
                        return Err(eyre!("rotation monetary workload must retain exact native instructions"));
                    };
                    refuse_supply_mutation(instructions.as_ref())?;
                    ensure!(!signed.fee_payment_intent().charge_limits().is_empty()
                        && signed.fee_payment_intent().charge_limits().iter().all(|limit| limit.kind == FeeChargeKind::Nexus),
                        "every rotation carrier must explicitly authorize its Nexus-only fee");
                    let original = amx::proofs::evidence(block.block(), index.try_into()?)?;
                    block.verify_transaction_execution(&root.network.network_id(), &original)?;
                    let fee = original.output.result().nexus_fee_receipt()
                        .ok_or_else(|| eyre!("rotation carrier has no authenticated fee outcome at {next}"))?;
                    fee.validate_for_network_input(&original.entrypoint, next).map_err(|error| eyre!(error))?;
                    ensure!(fee.fee_asset_id == amx::fee_asset()
                        && fee.dataspace_id == root.scope.dataspace_id()
                        && fee.settlement == NexusFeeSettlementV1::Burn
                        && !fee.fee_amount.is_zero()
                        && fee.debit_source == FeeDebitSource::Account(signed.authority().clone()),
                        "actual rotation fee differs from its authority, root, asset or burn contract");
                    burned = burned.checked_add(&fee.fee_amount)?;
                    charged_carriers = charged_carriers.checked_add(1).ok_or_else(|| eyre!("fee carrier count overflow"))?;
                    if let Some(bank) = bank {
                        // Only successful funding transfers affect the bank's fee
                        // principal; rejected carriers still pay their actual fee.
                        if original.output.result().is_ok() {
                            for instruction in instructions {
                                let phase = if instruction.as_any().is::<PrepareAmxV1>() {
                                    Some(&mut prepare)
                                } else if instruction.as_any().is::<RelayGlobalAmxHandoffV1>() {
                                    Some(&mut handoff)
                                } else if instruction.as_any().is::<SettleAmxV1>() {
                                    ensure!(receipts.fees[bank].as_ref() == Some(fee)
                                        && receipts.results[bank] == Some(iroha_crypto::HashOf::new(&original.output)),
                                        "the final Settle output and fee must match the recovered receipt");
                                    Some(&mut settle)
                                } else {
                                    None
                                };
                                if let Some(phase) = phase {
                                    consume_phase(phase, amx::CarrierReceipt {
                                        height: next,
                                        hash: signed.hash(),
                                        wire: Hash::new(signed.encode_wire_v1()?),
                                    })?;
                                }
                                if let Some(value) = transfer(instruction).filter(|value| value.source.definition() == &amx::fee_asset()) {
                                    move_funding(&mut bank_balances, value)?;
                                }
                            }
                        } else {
                            // No failed dispatch may appear as a charged input.
                            // Only the separately signed replay may pay for rejection.
                            consume_phase(&mut rejected, amx::CarrierReceipt {
                                height: next,
                                hash: signed.hash(),
                                wire: Hash::new(signed.encode_wire_v1()?),
                            })?;
                        }
                        let bucket = AssetId::with_scope(amx::fee_asset(), signed.authority().clone(),
                            AssetBalanceScope::Dataspace(root.scope.dataspace_id()));
                        subtract(&mut bank_balances, &bucket, &fee.fee_amount)?;
                    }
                }
            }
            tip = Some(block);
        }
        ensure!(charged_carriers > 0 && !burned.is_zero());
        ensure!(global_handoffs.is_empty(), "the final Global history lacks a paid boundary successor");
        ensure!(prepare.is_empty() && settle.is_empty() && handoff.is_empty(), "the final rotation history lacks a recovered AMX execution");
        ensure!(rejected.is_empty(), "the final rotation history lacks the exact paid rejection");
        let tip = tip.ok_or_else(|| eyre!("rotation has no authenticated final cut"))?;
        let world = cut.world_snapshot.authenticate(&tip)?;
        ensure!(world.schema_hash() == iroha_core::state::State::native_world_schema_hash_v1().map_err(|e| eyre!(e))?);
        // The authenticated complete table itself supplies the read bound. Signed
        // collection reads (every holder of every definition) supply only key
        // originals and claimed balances; the certified table authenticates each
        // row and the complete key set. No failed read or missing row is
        // interpreted as balance absence.
        let count = cut.world_snapshot.entries.iter().filter(|entry| entry.field_id == "world.assets").count();
        let assets = iroha_test_network::read_on_dedicated_thread(move || -> Result<_> {
            let text = |row: &norito::json::Value, field: &str| -> Result<String> {
                row.get(field)
                    .and_then(norito::json::Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| eyre!("collection row omits text field `{field}`"))
            };
            let mut assets = Vec::new();
            for row in client.list(Collection::AssetDefinitions, ListQuery::new().select(["id"])) {
                let definition: AssetDefinitionId = text(&row?, "id")?.parse()?;
                let holders = Collection::AssetHolders(definition);
                for holder in client.list(holders, ListQuery::new().select(["id", "quantity"])) {
                    let holder = holder?;
                    let id: AssetId = text(&holder, "id")?.parse()?;
                    let quantity: Quantity = text(&holder, "quantity")?.parse()?;
                    assets.push((id, quantity));
                    ensure!(assets.len() <= count, "asset collections list more rows than the certified complete table");
                }
            }
            Ok(assets)
        }).await?;
        ensure!(assets.len() == count, "asset rows differ from exact certified complete table count");
        world.verify_asset_keys_complete(&assets.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>())?;
        let mut fee_balances = Balances::new();
        let mut principal_balances = Balances::new();
        for (id, quantity) in assets {
            world.verify_table_value("world.assets", &id, &AssetValue::new(quantity.clone()))?;
            if id.definition() == &amx::fee_asset() {
                ensure!(fee_balances.insert(id, quantity).is_none());
            } else if let Some(bank) = bank {
                ensure!(id.definition() == &amx::currency(bank));
                ensure!(principal_balances.insert(id, quantity).is_none());
            }
        }
        world.verify_table_value("world.asset_definitions", &amx::fee_asset(), &definition)?;
        let expected_supply = initial_supply.checked_sub(&burned)?;
        let actual_sum = fee_balances.values().try_fold(Quantity::zero(), |sum, value| sum.checked_add(value))?;
        ensure!(definition.total_quantity() == &expected_supply && actual_sum == expected_supply,
            "all original carrier burns must reconcile both authenticated supply and the complete fee-asset inventory");
        if let Some(bank) = bank {
            let principal = principal.ok_or_else(|| eyre!("missing bank principal definition"))?;
            world.verify_table_value("world.asset_definitions", &amx::currency(bank), &principal)?;
            verify_principal(bank, principal.total_quantity(), &principal_balances)?;
            if bank == 1 {
                for signer in [amx::relay(2), amx::recovery(2)] {
                    let bucket = AssetId::with_scope(amx::fee_asset(), amx::account(&signer),
                        AssetBalanceScope::Dataspace(amx::DATASPACES[bank]));
                    ensure!(!fee_balances.contains_key(&bucket),
                        "delayed bank must exhaust both independently metered balances");
                }
            }
            bank_balances.retain(|_, amount| !amount.is_zero());
            ensure!(fee_balances == bank_balances,
                "every bank fee balance must equal actual genesis funding and successful transfers less every charged carrier");
        }
        eprintln!(
            "verified AMX rotation root={} tip={height} charged={charged_carriers} burned={burned} fee_supply={expected_supply}",
            root.index
        );
        Ok(())
    })
}

#[test]
fn final_global_cut_requires_all_three_original_handoffs_and_exact_successor_authority()
-> Result<()> {
    use iroha_core::sumeragi::test_chain::NativeFinalityFixture;

    init_instruction_registry();
    let fixture = NativeFinalityFixture::start("rotation-global-handoff-order");
    let genesis = fixture
        .verifier()
        .verify_retained_decision(fixture.genesis_proof())?;
    let authorized = &genesis.commitment().schedule.current;
    let mut changed = authorized.clone();
    changed.authorization.authority_generation += 1;
    let original = [1, 2, 3].map(|id| evidence::BoundaryId::new(&[id], &[id]));
    let mut remaining = original.as_slice();
    for (index, height) in [SELECTION + 1, TARGET_FIRST, ROTATION_HISTORY_BOUND]
        .into_iter()
        .enumerate()
    {
        let id = original[index];
        let wrong_result = evidence::BoundaryId::new(&[u8::try_from(index + 1)?], b"other");
        for (actual, at, active) in [
            (wrong_result, height, authorized),
            (original[(index + 1) % 3], height, authorized),
            (id, height + 1, authorized),
            (id, height, &changed),
        ] {
            assert!(
                consume_global_handoff(&mut remaining, actual, at, authorized, active).is_err()
            );
            assert_eq!(remaining, &original[index..]);
        }
        consume_global_handoff(&mut remaining, id, height, authorized, authorized)?;
        assert!(
            consume_global_handoff(&mut remaining, id, height, authorized, authorized).is_err()
        );
        assert_eq!(remaining.is_empty(), height == ROTATION_HISTORY_BOUND);
    }
    Ok(())
}

#[test]
fn final_rotation_cut_requires_the_original_signed_phase_once() {
    let original = amx::CarrierReceipt {
        height: 3,
        hash: iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"original intent")),
        wire: Hash::new(b"original signed carrier"),
    };
    let successor = amx::CarrierReceipt {
        height: 4,
        ..original
    };
    let history = [original, successor];
    let mut expected = history.as_slice();
    for replacement in [
        amx::CarrierReceipt {
            height: 4,
            ..original
        },
        amx::CarrierReceipt {
            hash: iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"different intent")),
            ..original
        },
        amx::CarrierReceipt {
            wire: Hash::new(b"different signature"),
            ..original
        },
    ] {
        assert!(consume_phase(&mut expected, replacement).is_err());
        assert_eq!(expected, history.as_slice());
    }
    consume_phase(&mut expected, original).unwrap();
    assert_eq!(expected, &[successor]);
    assert!(consume_phase(&mut expected, original).is_err());
    consume_phase(&mut expected, successor).unwrap();
    assert!(expected.is_empty());
    assert!(consume_phase(&mut expected, original).is_err());
}

#[test]
fn only_the_exact_rejected_replay_is_charged_once_on_the_delayed_bank() {
    let replay = amx::CarrierReceipt {
        height: 10,
        hash: iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"replay intent")),
        wire: Hash::new(b"signed replay"),
    };
    let mut original = replay;
    original.wire = Hash::new(b"other authorization");
    for bank in [None, Some(0), Some(1)] {
        let mut expected = paid_rejections(bank, &replay);
        assert!(consume_phase(&mut expected, original).is_err());
        assert_eq!(
            consume_phase(&mut expected, replay).is_ok(),
            bank == Some(1)
        );
        assert!(expected.is_empty());
        assert!(consume_phase(&mut expected, replay).is_err());
    }
}

#[test]
fn final_rotation_principal_rejects_wrong_supply_double_credit_and_other_holders() {
    for (bank, moved) in amx::LEG_AMOUNTS.into_iter().enumerate() {
        let asset = |owner| {
            AssetId::with_scope(
                amx::currency(bank),
                amx::account(&owner),
                AssetBalanceScope::Dataspace(amx::DATASPACES[bank]),
            )
        };
        let supply = Quantity::from(amx::PRINCIPAL);
        let holdings = |credit| {
            Balances::from([
                (
                    asset(amx::payer(bank)),
                    Quantity::from(amx::PRINCIPAL - credit),
                ),
                (asset(amx::payer(1 - bank)), Quantity::from(credit)),
            ])
        };
        let mut original = holdings(moved);
        verify_principal(bank, &supply, &original).unwrap();
        assert!(verify_principal(bank, &Quantity::from(amx::PRINCIPAL + 1), &original).is_err());
        assert!(verify_principal(bank, &supply, &holdings(2 * moved)).is_err());
        original.insert(asset(amx::relay(bank + 1)), Quantity::one());
        assert!(verify_principal(bank, &supply, &original).is_err());
    }
}

#[test]
fn bank_fee_history_accounts_exact_funding_and_refuses_missing_or_excess_debits() {
    let source = AssetId::with_scope(
        amx::fee_asset(),
        amx::account(&amx::payer(1)),
        AssetBalanceScope::Dataspace(amx::DATASPACES[1]),
    );
    let recipient = amx::account(&amx::relay(2));
    let destination = AssetId::with_scope(amx::fee_asset(), recipient.clone(), *source.scope());
    let mut balances = Balances::from([(source.clone(), Quantity::from(100_u32))]);
    move_funding(
        &mut balances,
        &Transfer::asset_quantity(source.clone(), 40_u32, recipient),
    )
    .unwrap();
    subtract(&mut balances, &source, &Quantity::from(2_u32)).unwrap();
    subtract(&mut balances, &destination, &Quantity::from(40_u32)).unwrap();
    assert_eq!(balances[&source], Quantity::from(58_u32));
    assert_eq!(balances[&destination], Quantity::zero());
    let original = balances.clone();
    assert!(subtract(&mut balances, &destination, &Quantity::one()).is_err());
    assert_eq!(balances, original);
    let absent = AssetId::of(amx::fee_asset(), amx::account(&amx::payer(0)));
    assert!(subtract(&mut balances, &absent, &Quantity::one()).is_err());
    assert_eq!(balances, original);
}

#[test]
fn rotation_fee_inventory_refuses_post_genesis_fee_supply_changes() {
    let asset = AssetId::of(amx::fee_asset(), amx::account(&amx::genesis_key(0)));
    assert!(refuse_supply_mutation(&[Mint::asset_quantity(1_u32, asset.clone()).into()]).is_err());
    assert!(refuse_supply_mutation(&[Burn::asset_quantity(1_u32, asset.clone()).into()]).is_err());
    let other = AssetId::of(customer_asset(), customer());
    assert!(refuse_supply_mutation(&[Mint::asset_quantity(1_u32, other.clone()).into()]).is_err());
    assert!(refuse_supply_mutation(&[Burn::asset_quantity(1_u32, other).into()]).is_err());
    refuse_supply_mutation(&[
        Transfer::asset_quantity(asset, 1_u32, amx::account(&amx::relay(0))).into(),
    ])
    .unwrap();
}
