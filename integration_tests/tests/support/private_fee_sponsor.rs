//! Paid private sponsorship on a signed child with four real validators.
//! One test pins a fixture parent. A second relays the same paid history to a live parent.

use super::*;
use iroha_data_model::{
    asset::AssetDefinitionId,
    block::consensus::NexusFeeSettlementV1,
    isi::{RegisterBox, Transfer, TransferBox, nexus::*},
    nexus::{
        FeeDebitSource, FeeSponsorAssetBudget, FeeSponsorBeneficiaryLimit, FeeSponsorEligibility,
        FeeSponsorNativeInstructionSelector, FeeSponsorPrivatePaymentSelector, FeeSponsorProgram,
        FeeSponsorProgramId, FeeSponsorProgramRevision, FeeSponsorRule, FeeSponsorRuleEffect,
        FeeSponsorRuleSelector,
    },
    private_dataspace::PrivateDataspaceCursor,
    query::asset::FindAssetById,
    transaction::TransactionEntrypoint,
};
use iroha_test_samples::{BOB_ID, BOB_KEYPAIR, CARPENTER_ID, CARPENTER_KEYPAIR};

#[path = "private_fee_sponsor/anchor.rs"]
mod anchor;
mod paid_execution;

const MODULE: &str = "iroha.dataspace.fee_sponsorship.v1";
const FUND: u32 = 100_000;
const EPOCH: u64 = 8;

pub(super) fn custody() -> AccountId {
    AccountId::protocol(
        iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY,
        &[
            b"private-sponsor-qualification",
            &home().as_u64().to_be_bytes(),
        ],
    )
}

fn currency() -> AssetDefinitionId {
    iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id
}

fn bucket(id: &AccountId) -> AssetId {
    AssetId::with_scope(currency(), id.clone(), AssetBalanceScope::Dataspace(home()))
}

fn program() -> FeeSponsorProgramId {
    FeeSponsorProgramId::new(ALICE_ID.clone(), "child_payments".parse().unwrap())
}

fn pinned() -> FeePaymentIntent {
    FeePaymentIntent::sponsor(program(), 1, Vec::new(), None)
}

fn enroll(beneficiary: &AccountId) -> EnrollFeeSponsorBeneficiary {
    EnrollFeeSponsorBeneficiary {
        program_id: program(),
        beneficiary: beneficiary.clone(),
    }
}

fn setup(at: u64) -> Result<Vec<InstructionBox>> {
    let native = |wire: &str| {
        FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
            wire_id: wire.to_owned(),
            asset_definition_id: None,
        })
    };
    let revision = FeeSponsorProgramRevision {
        program_id: program(),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "local".parse()?,
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![
                native(Log::WIRE_ID),
                native(RegisterBox::WIRE_ID),
                FeeSponsorRuleSelector::PrivatePayment(FeeSponsorPrivatePaymentSelector {
                    wire_id: TransferBox::WIRE_ID.into(),
                    asset_definition_id: currency(),
                    recipient: ALICE_ID.clone(),
                    max_amount: 10u32.into(),
                }),
                // One Log costs one base, one instruction and 13 gas units. Bob's
                // controller is already recorded. His ordinary fee balance is zero.
                FeeSponsorRuleSelector::BeneficiaryLimit(FeeSponsorBeneficiaryLimit {
                    beneficiary: BOB_ID.clone(),
                    per_epoch: 15u32.into(),
                }),
            ],
        }],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id: currency(),
            // Account registration includes a 32 Ki-gas metadata read and a controller write.
            per_transaction: 40_000u32.into(),
            per_block: 50_000u32.into(),
            per_program_epoch: 80_000u32.into(),
            per_beneficiary_epoch: 50_000u32.into(),
            reserve_floor: 100u32.into(),
            epoch_length_blocks: EPOCH.try_into()?,
        }],
    };
    revision.validate()?;
    Ok(vec![
        CreateFeeSponsorProgram {
            program: FeeSponsorProgram::new(program(), ALICE_ID.clone()),
        }
        .into(),
        StageFeeSponsorProgramRevision { revision }.into(),
        FundFeeSponsorProgram {
            program_id: program(),
            asset_definition_id: currency(),
            amount: FUND.into(),
        }
        .into(),
        enroll(&BOB_ID).into(),
        enroll(&CARPENTER_ID).into(),
        ActivateFeeSponsorProgramRevision {
            program_id: program(),
            revision: 1,
            activate_at_height: at,
        }
        .into(),
    ])
}

// Reuse the network's actual resolver, including source-bound release admission.
// The digest identifies these executable bytes. Release approval is a separate decision.
fn candidate_digest() -> Result<[u8; 32]> {
    let program = iroha_test_network::Program::Irohad.resolve_skip_build()?;
    let binary = std::fs::File::open(program.diagnostic_path()?)?;
    let metadata = binary.metadata()?;
    ensure!(metadata.is_file() && metadata.len() > 0);
    let (digest, bytes) = iroha_crypto::sha256_reader_bounded(binary, metadata.len())?;
    ensure!(
        bytes == metadata.len(),
        "validator candidate changed during hashing"
    );
    program.revalidate()?;
    Ok(digest)
}

fn activate(
    network: &Network,
    client: &Client,
    parent_network_id: NetworkId,
) -> Result<ChangeSetV1> {
    let original = iroha_core::runtime::guarded_child_foundation_selection_id()?;
    let digest = candidate_digest()?;
    eprintln!("private sponsor validator SHA-256 {}", hex::encode(digest));
    let change = draft_with_qualification(network, MODULE, harness::tip(client)? + 12, digest)?;
    ensure!(change.predecessor == original && change.successor != original);
    let id = change.id()?;
    let schedule = certificate_for_parent(
        network,
        parent_network_id,
        &policy(),
        0,
        ChildRuntimeAdminActionV1::Schedule {
            change_set: change.clone(),
            provenance: Vec::new(),
        },
        usize::from(policy().threshold),
    )?;
    let scheduled = applied_on_every_validator(network, client.submit(schedule, fee())?)?;
    support(network, client, id, original, 4)?;
    carry(network, client, change.effective_height)?;
    assert_record(
        network,
        id,
        ChangeSetStatusV1::Activated(change.effective_height),
        change.successor,
        4,
    )?;
    eprintln!(
        "private sponsor scheduled at {scheduled}, selected at {}, four attestations, change {id}",
        change.effective_height
    );
    Ok(change)
}

fn balance(client: &Client, owner: &AccountId) -> Result<Quantity> {
    Ok(client
        .client()
        .query_single(FindAssetById::new(bucket(owner)))?
        .value()
        .clone())
}

#[derive(Debug, PartialEq, Eq)]
struct ChildAudit {
    context: Hash,
    burned: Quantity,
    decisions: Vec<PrivateDataspaceCursor>,
}

// Every validator supplies the whole history, so a missing, duplicated, substituted
// or unpaid rejection cannot masquerade as the expected balance after restart.
fn audit(
    network: &Network,
    tip: u64,
    expected: &BTreeMap<HashOf<SignedTransaction>, u64>,
    rejected: u64,
) -> Result<ChildAudit> {
    let original = child_verifier(network)?;
    let mut agreed = None;
    for peer in network.validators() {
        let client = peer.client();
        ensure!(harness::tip(&client)? == tip);
        let mut verifier = original.clone();
        let mut seen = BTreeMap::new();
        let mut failed = false;
        let mut total = Quantity::zero();
        let mut end = None;
        let mut decisions = Vec::new();
        for height in 1..=tip {
            let proof = client
                .client()
                .get_sumeragi_finality_proof(height.try_into()?, verifier.root_scope())?;
            let certified = verifier.verify(&proof)?;
            end = Some(certified.context_id());
            decisions.push(PrivateDataspaceCursor {
                height: certified.height(),
                consensus_hash: certified.core_hash().0,
                result: certified.result().0,
            });
            if height == 1 {
                continue;
            }
            let block = certified.block();
            ensure!(
                block.network_entrypoints().next().is_some(),
                "empty paid block"
            );
            for (index, entrypoint) in block.network_entrypoints().enumerate() {
                let TransactionEntrypoint::External(tx) = entrypoint else {
                    return Err(eyre!("unexpected carrier"));
                };
                let Some((id, revision)) = tx.fee_payment_intent().sponsor_program() else {
                    continue;
                };
                ensure!(id == &program() && revision == 1);
                let original = paid_execution::evidence(block, index.try_into()?)?;
                certified.verify_transaction_execution(&network.network_id(), &original)?;
                let result = original.output.result();
                let receipt = result
                    .nexus_fee_receipt()
                    .ok_or_else(|| eyre!("missing fee at height {height}"))?;
                receipt
                    .validate_for_network_input(&original.entrypoint, height)
                    .map_err(|e| eyre!(e))?;
                ensure!(
                    receipt.fee_asset_id == currency()
                        && receipt.dataspace_id == home()
                        && receipt.settlement == NexusFeeSettlementV1::Burn
                        && receipt.lease_id.is_none()
                        && receipt.program_revision == Some(1)
                        && receipt.debit_source == FeeDebitSource::SponsorProgram(program())
                        && !receipt.fee_amount.is_zero()
                );
                total = total.checked_add(&receipt.fee_amount)?;
                if result.is_ok() {
                    ensure!(seen.insert(tx.hash(), height).is_none());
                } else {
                    ensure!(!failed && height == rejected && tx.authority() == &*CARPENTER_ID);
                    failed = true;
                }
            }
        }
        ensure!(
            failed && &seen == expected,
            "unexpected sponsored outcomes on {}",
            peer.mnemonic()
        );
        let remaining = Quantity::from(FUND).checked_sub(&total)?;
        ensure!(
            balance(&client, &custody())? == remaining
                && balance(&client, &CARPENTER_ID)? == Quantity::one()
        );
        let cut = ChildAudit {
            context: end.ok_or_else(|| eyre!("missing child tip"))?,
            burned: total,
            decisions,
        };
        if let Some(previous) = &agreed {
            ensure!(
                previous == &cut,
                "validators disagree on the paid child history"
            );
        } else {
            agreed = Some(cut);
        }
    }
    agreed.ok_or_else(|| eyre!("no validator supplied sponsorship evidence"))
}

#[test]
fn four_validators_qualify_private_fee_sponsorship() -> Result<()> {
    qualify(None)
}

#[test]
#[ignore = "8 validators across 2 roots; use IROHA_TEST_NETWORK_PARALLELISM=2 and isolated permits"]
fn four_validators_anchor_private_fee_sponsorship() -> Result<()> {
    let Some((global, runtime)) = sandbox::start_network_blocking_or_skip(
        anchor::builder()?,
        "four_validators_anchor_private_fee_sponsorship_parent",
    )?
    else {
        return Ok(());
    };
    ensure!(global.validators().len() == 4);
    qualify(Some((&global, &runtime)))
}

fn qualify(global: Option<(&Network, &tokio::runtime::Runtime)>) -> Result<()> {
    let parent_network_id = global.map_or_else(parent, |(network, _)| network.network_id());
    let Some((network, runtime)) = sandbox::start_network_blocking_or_skip(
        child_builder(true, parent_network_id)?,
        "four_validators_qualify_private_fee_sponsorship",
    )?
    else {
        return Ok(());
    };
    runtime.block_on(network.ensure_blocks(1))?;
    ensure!(network.validators().len() == 4);
    let alice = network.client();
    let bob = network.validators()[1].client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());
    let new_user =
        network.validators()[2].client_for(&CARPENTER_ID, CARPENTER_KEYPAIR.private_key().clone());
    // Try an ordinary credit while only the guarded foundation is selected.
    ensure!(
        alice
            .submit(
                Transfer::asset_quantity(bucket(&ALICE_ID), 1u32, custody()),
                fee()
            )
            .is_err()
    );
    harness::await_height_on_every_peer(&network, harness::tip(&alice)?)?;
    let change = activate(&network, &alice, parent_network_id)?;
    let due = change.effective_height + 2;
    let setup_hash = alice
        .submit_all(setup(due)?, fee())
        .wrap_err("stage, fund, enroll and schedule")?;
    ensure!(applied_on_every_validator(&network, setup_hash)? == due - 1);
    let observation = bob.effective_private_fee_sponsor_program(&program(), home())?;
    ensure!(observation.next_block_height == due && observation.confirmed_intent(2, None).is_err());
    let intent = observation
        .confirmed_intent(1, None)
        .map_err(|e| eyre!(e))?;
    let mut expected = BTreeMap::new();
    let mut applied = |hash| -> Result<u64> {
        let height = applied_on_every_validator(&network, hash)?;
        ensure!(expected.insert(hash, height).is_none());
        Ok(height)
    };
    // A prospective signer cannot discover a program. It already knows the
    // approved revision, and can request only a bare registration of itself.
    ensure!(
        new_user
            .effective_private_fee_sponsor_program(&program(), home())
            .is_err()
    );
    let registered = new_user
        .submit(
            Register::account(Account::new(CARPENTER_ID.clone())),
            pinned(),
        )
        .wrap_err_with(|| {
            let failure = (|| -> Result<_> {
                let mut verifier = child_verifier(&network)?;
                for height in 1..=due {
                    let proof = alice
                        .client()
                        .get_sumeragi_finality_proof(height.try_into()?, verifier.root_scope())?;
                    let block = verifier.verify(&proof)?;
                    if height == due {
                        let tx = paid_execution::evidence(block.block(), 0)?;
                        block.verify_transaction_execution(&network.network_id(), &tx)?;
                        return Ok(format!("{:?}", tx.output));
                    }
                }
                Err(eyre!("no registration outcome"))
            })();
            format!("sponsored self-registration at due height {due}, certified output {failure:?}")
        })?;
    ensure!(applied(registered)? == due);
    let funded = alice.submit(
        Transfer::asset_quantity(bucket(&ALICE_ID), 3u32, CARPENTER_ID.clone()),
        fee(),
    )?;
    applied_on_every_validator(&network, funded)?;
    let payment = |amount: u32, recipient: &AccountId| {
        Transfer::asset_quantity(bucket(&CARPENTER_ID), amount, recipient.clone())
    };
    let refused = |client: &Client, instruction: InstructionBox, code: &str| -> Result<()> {
        let error = client
            .submit(instruction, pinned())
            .expect_err("must refuse before inclusion");
        ensure!(
            format!("{error:?}").contains(&format!("fee_code={code} ")),
            "expected {code}, got {error:?}"
        );
        Ok(())
    };
    refused(
        &new_user,
        payment(11, &ALICE_ID).into(),
        "operation_not_allowed",
    )?;
    refused(
        &new_user,
        payment(1, &BOB_ID).into(),
        "operation_not_allowed",
    )?;
    let paid = applied(
        new_user
            .submit(payment(2, &ALICE_ID), pinned())
            .wrap_err("sponsored local payment")?,
    )?;
    ensure!(new_user.submit(payment(2, &ALICE_ID), pinned()).is_err());
    let rejected = paid + 1;
    harness::await_height_on_every_peer(&network, rejected)?;
    ensure!(balance(&alice, &CARPENTER_ID)? == Quantity::one());
    // Gas includes each byte of the message. Compare equal-priced probes.
    let log = |text: &str| {
        assert_eq!(text.len(), 5);
        Log::new(Level::INFO, text.into())
    };
    let exhausted = "program_transaction_limit_exceeded";
    let mut next = rejected + 1;
    if (next - 1) % EPOCH > EPOCH - 4 {
        next = (next - 1).div_ceil(EPOCH) * EPOCH + 1;
        carry(&network, &alice, next - 1)?;
    }
    let first = applied(
        bob.submit(log("first"), intent)
            .wrap_err("exact beneficiary ceiling")?,
    )?;
    ensure!(first == next);
    refused(&bob, log("again").into(), exhausted)?;
    let revoke = alice.submit(
        UnenrollFeeSponsorBeneficiary {
            program_id: program(),
            beneficiary: BOB_ID.clone(),
        },
        fee(),
    )?;
    applied_on_every_validator(&network, revoke)?;
    ensure!(
        bob.effective_private_fee_sponsor_program(&program(), home())
            .is_err()
    );
    refused(&bob, log("stale").into(), "beneficiary_not_eligible")?;
    applied_on_every_validator(&network, alice.submit(enroll(&BOB_ID), fee())?)?;
    bob.effective_private_fee_sponsor_program(&program(), home())?;
    refused(&bob, log("spent").into(), exhausted)?;
    let boundary = first.div_ceil(EPOCH) * EPOCH;
    carry(&network, &alice, boundary)?;
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| bob.submit(log("fresh"), pinned()));
        let b = new_user.submit(log("other"), pinned());
        (a.join().expect("sponsor submitter"), b)
    });
    let rolled = applied(one.wrap_err("beneficiary rollover")?)?;
    let tip = rolled.max(applied(two.wrap_err("concurrent beneficiary")?)?);
    ensure!(rolled > boundary);
    let before = audit(&network, tip, &expected, rejected)?;
    eprintln!(
        "private sponsor registration {due}, paid {paid}, included rejection {rejected}, rollover {rolled}, total burn {}, certified tip {tip} {}",
        before.burned, before.context
    );
    restart(&network, &runtime, tip)?;
    ensure!(audit(&network, tip, &expected, rejected)? == before);
    assert_record(
        &network,
        change.id()?,
        ChangeSetStatusV1::Activated(change.effective_height),
        change.successor,
        4,
    )?;
    refused(&bob, log("after").into(), exhausted)?;
    ensure!(harness::tip(&alice)? == tip);
    eprintln!(
        "all four validators recovered the identical fee history and spent beneficiary counter without successor traffic"
    );
    if let Some((global, parent_runtime)) = global {
        anchor::qualify(global, parent_runtime, &network, &before)?;
        ensure!(
            harness::tip(&alice)? == tip,
            "unexpected child traffic during relay"
        );
    }
    ensure!(
        candidate_digest()? == change.qualification,
        "validator candidate changed"
    );
    Ok(())
}

fn restart(network: &Network, runtime: &tokio::runtime::Runtime, tip: u64) -> Result<()> {
    for peer in network.validators() {
        runtime.block_on(peer.shutdown());
    }
    for peer in network.validators() {
        let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
        runtime.block_on(peer.start_checked(layers.iter(), None))?;
    }
    harness::await_height_on_every_peer(network, tip)
}
