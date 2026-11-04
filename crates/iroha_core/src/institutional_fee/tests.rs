//! Native component execution, not Parliament activation or certified finality qualification.
//! Pricing/custody uses the existing real native payout component fixture; the explicit candidate
//! is applied structurally only so these tests can exercise admission and atomic collection.
use super::*;
use crate::smartcontracts::Execute;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{isi::institutional_fee::*, prelude::*};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigInstructionBox, MultisigProposalId, MultisigProposalNonce,
    MultisigPropose, MultisigRegister,
};
use std::{
    collections::BTreeMap,
    num::{NonZeroU16, NonZeroU64},
};
const START: u64 = 1_793_451_600_000 + 1_000;
fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
}
fn actor(seed: u8) -> AccountId {
    AccountId::new(key(seed).public_key().clone())
}
fn native_spec() -> MultisigSpec {
    MultisigSpec::new(
        BTreeMap::from([(actor(21), 1), (actor(22), 1)]),
        NonZeroU16::new(2).unwrap(),
        NonZeroU64::new(INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS).unwrap(),
    )
}
fn payer() -> AccountId {
    AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            [21, 22]
                .map(|n| MultisigMember::new(key(n).public_key().clone(), 1).unwrap())
                .to_vec(),
        )
        .unwrap(),
    )
}
fn with_candidate(
    stx: &mut StateTransaction<'_, '_>,
    policy: &ValidationFeePolicyV1,
    body: impl FnOnce(&mut StateTransaction<'_, '_>),
) {
    register_payer(stx, policy);
    with_candidate_selection(stx, body);
}

fn register_payer(stx: &mut StateTransaction<'_, '_>, policy: &ValidationFeePolicyV1) {
    crate::smartcontracts::isi::multisig::execute_multisig_instruction(
        stx,
        &actor(21),
        MultisigInstructionBox::Register(MultisigRegister {
            account: actor(23),
            home_domain: None,
            spec: native_spec(),
            uaid: None,
        }),
    )
    .unwrap();
    assert!(
        crate::retail_fee::account_state(&stx.world, &payer())
            .unwrap()
            .is_none()
    );
    assert_eq!(policy.ds_scale, 2);
    assert!(is_registered_signatory(&stx.world, &payer(), &actor(21)).unwrap());
    assert!(is_registered_signatory(&stx.world, &payer(), &actor(22)).unwrap());
    assert!(!is_registered_signatory(&stx.world, &payer(), &actor(23)).unwrap());
}

fn with_candidate_selection(
    stx: &mut StateTransaction<'_, '_>,
    body: impl FnOnce(&mut StateTransaction<'_, '_>),
) {
    let catalog = crate::runtime::release_catalog()
        .unwrap()
        .with_institutional_selector(InstitutionalFeeWindowPolicyV1 {
            schema_version: 1,
            network_id: *stx.network_id(),
            max_approval_window_ms: INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS,
            institutional_multisig_accounts: vec![payer()],
        })
        .unwrap();
    let change = catalog
        .institutional_activation(
            stx.world.runtime_selection.get(),
            &crate::runtime::change_set::PublishedDefinitions(&stx.world.runtime_definitions),
            *stx.network_id(),
            stx.block_height(),
            [4; 32],
        )
        .unwrap();
    let applied = change
        .apply(
            stx.world.runtime_selection.get(),
            &crate::runtime::change_set::PublishedDefinitions(&stx.world.runtime_definitions),
        )
        .unwrap();
    for (id, descriptor) in applied.published {
        stx.world.runtime_definitions.insert(id, descriptor);
    }
    *stx.world.runtime_selection.get_mut() = applied.selection;
    crate::runtime::catalog::test_catalog::with_catalog(catalog, || {
        body(stx);
    });
}
fn signed_admission(
    network: iroha_data_model::NetworkId,
    now_ms: u64,
    seed: u8,
    instruction: InstructionBox,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        network,
        actor(seed),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            NonZeroU64::new(1_000_000),
        ),
    )
    .with_instructions([instruction]);
    builder.set_creation_time(std::time::Duration::from_millis(now_ms));
    builder.set_ttl(std::time::Duration::from_millis(60_000));
    builder.sign(key(seed).private_key())
}
fn admit(stx: &mut StateTransaction<'_, '_>, seed: u8, instruction: InstructionBox) {
    let tx = signed_admission(
        *stx.network_id(),
        stx.block_unix_timestamp_ms(),
        seed,
        instruction,
    );
    service_admit(&tx, stx).unwrap();
}

fn create(
    stx: &mut StateTransaction<'_, '_>,
    policy: &ValidationFeePolicyV1,
) -> InstitutionalFeeProposalV1 {
    let terms = quote_payment(
        &stx.world,
        *stx.network_id(),
        stx.block_height(),
        stx.block_unix_timestamp_ms(),
        AssetId::new(policy.ds_asset_id.clone(), payer()),
        actor(21),
        100,
    )
    .unwrap();
    assert_eq!(
        terms.expires_at_ms,
        (stx.block_unix_timestamp_ms() + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS).min(
            iroha_data_model::validation_fee::honiara_month_bounds(stx.block_unix_timestamp_ms())
                .unwrap()
                .1,
        )
    );
    let instruction = ProposeInstitutionalPaymentV1 {
        proposal_nonce: [11; 32],
        terms,
    };
    let id = institutional_proposal_id_v1(
        &instruction.terms.network_id,
        &payer(),
        &instruction.proposal_nonce,
    )
    .unwrap();
    admit(stx, 21, instruction.clone().into());
    instruction.execute(&actor(21), stx).unwrap();
    service_finalize(stx).unwrap();
    stx.world
        .institutional_fee_proposals_v1
        .get(&(payer(), id.into()))
        .unwrap()
        .clone()
}
fn approval(proposal: &InstitutionalFeeProposalV1) -> ApproveInstitutionalPaymentV1 {
    ApproveInstitutionalPaymentV1 {
        account_id: payer(),
        proposal_id: proposal.proposal_id,
        terms_hash: proposal.terms_hash,
    }
}
/// Admit one genuine original without approval or monetary execution.
pub(crate) fn with_pending_original(
    body: impl FnOnce(&mut StateTransaction<'_, '_>, &InstitutionalFeeProposalV1),
) {
    crate::retail_fee_tests::fixture(START, |stx, policy| {
        with_candidate(stx, &policy, |stx| {
            let proposal = create(stx, &policy);
            assert_eq!(proposal.status, InstitutionalFeeProposalStatusV1::Pending);
            body(stx, &proposal);
        });
    });
}

/// Execute one actual native component payment for independent storage/retention regressions.
pub(crate) fn with_executed_original(
    body: impl FnOnce(&mut StateTransaction<'_, '_>, &InstitutionalFeeProposalV1),
) {
    crate::retail_fee_tests::fixture(START, |stx, policy| {
        with_candidate(stx, &policy, |stx| {
            let source = AssetId::new(policy.ds_asset_id.clone(), payer());
            **stx
                .world
                .asset_or_insert_exact(&source, Quantity::zero())
                .unwrap() = "2.00".parse().unwrap();
            let proposal = create(stx, &policy);
            let instruction = approval(&proposal);
            admit(stx, 22, instruction.clone().into());
            instruction.execute(&actor(22), stx).unwrap();
            service_finalize(stx).unwrap();
            let terminal = stx
                .world
                .institutional_fee_proposals_v1
                .get(&(payer(), proposal.proposal_id.into()))
                .unwrap()
                .clone();
            assert_eq!(terminal.status, InstitutionalFeeProposalStatusV1::Executed);
            body(stx, &terminal);
        });
    });
}

#[test]
fn genuine_native_quorum_collects_exact_principal_fee_and_one_receipt() {
    crate::retail_fee_tests::fixture(START, |stx, policy| {
        with_candidate(stx, &policy, |stx| {
            let source = AssetId::new(policy.ds_asset_id.clone(), payer());
            **stx
                .world
                .asset_or_insert_exact(&source, Quantity::zero())
                .unwrap() = "2.00".parse().unwrap();
            let proposal = create(stx, &policy);
            assert!(
                stx.world
                    .institutional_fee_receipts_v1
                    .iter()
                    .next()
                    .is_none()
            );
            let instruction = approval(&proposal);
            admit(stx, 22, instruction.clone().into());
            instruction.execute(&actor(22), stx).unwrap();
            assert!(stx.institutional_fee_execution.is_some());
            service_finalize(stx).unwrap();
            assert_eq!(
                stx.world.assets().get(&source).unwrap().as_ref(),
                &"0.90".parse::<Quantity>().unwrap()
            );
            let terminal = stx
                .world
                .institutional_fee_proposals_v1
                .get(&(payer(), proposal.proposal_id.into()))
                .unwrap();
            assert_eq!(terminal.status, InstitutionalFeeProposalStatusV1::Executed);
            assert_eq!(terminal.approvals.len(), 2);
            validate_retained_proposal_spec(terminal).unwrap();
            let receipt = stx
                .world
                .institutional_fee_receipts_v1
                .get(&(payer(), 1))
                .unwrap();
            receipt.validate().unwrap();
            assert_eq!(receipt.terms, proposal.terms);
            assert_eq!(receipt.collected_minor_units, 10);
            assert_eq!(receipt.waived_minor_units, 0);
            assert_eq!(
                stx.world
                    .institutional_fee_heads_v1
                    .get(&payer())
                    .unwrap()
                    .receipt_hash,
                receipt.receipt_hash().unwrap()
            );
            assert!(approval(&proposal).execute(&actor(22), stx).is_err());
        })
    });
}
#[test]
fn maker_replay_changed_terms_and_extra_leg_never_obtain_a_payment_permit() {
    crate::retail_fee_tests::fixture(START, |stx, policy| {
        with_candidate(stx, &policy, |stx| {
            let source = AssetId::new(policy.ds_asset_id.clone(), payer());
            **stx
                .world
                .asset_or_insert_exact(&source, Quantity::zero())
                .unwrap() = "2.00".parse().unwrap();
            let proposal = create(stx, &policy);
            let before = stx.world.assets().get(&source).unwrap().as_ref().clone();
            assert!(approval(&proposal).execute(&actor(21), stx).is_err());
            let mut wrong = approval(&proposal);
            wrong.terms_hash = Hash::new(b"changed consent");
            assert!(wrong.execute(&actor(22), stx).is_err());
            assert!(stx.institutional_fee_execution.is_none());
            assert_eq!(stx.world.assets().get(&source).unwrap().as_ref(), &before);
            assert_eq!(
                stx.world
                    .institutional_fee_proposals_v1
                    .get(&(payer(), proposal.proposal_id.into()))
                    .unwrap(),
                &proposal
            );
            assert!(
                stx.world
                    .institutional_fee_receipts_v1
                    .iter()
                    .next()
                    .is_none()
            );
            let instruction = approval(&proposal);
            admit(stx, 22, instruction.clone().into());
            instruction.execute(&actor(22), stx).unwrap();
            assert!(
                service_record_payment(stx, &source, &actor(21), &"1.00".parse().unwrap()).is_err(),
                "a second principal cannot reuse the permit"
            );
            // This disposable component overlay is deliberately not applied after refusal.
        })
    });
}
#[test]
fn cancellation_is_exact_quorum_scoped_and_never_executes_original_payment() {
    use iroha_executor_data_model::isi::multisig::{
        MultisigApprovalOutcomeStatusV1, MultisigApprovalOutcomeV1,
    };
    crate::retail_fee_tests::fixture_block(START, |block, policy| {
        let mut setup = block.transaction();
        let mut retained = None;
        with_candidate(&mut setup, &policy, |stx| {
            retained = Some((
                create(stx, &policy),
                crate::runtime::release_catalog().unwrap().clone(),
            ));
        });
        let (proposal, catalog) = retained.unwrap();
        crate::runtime::catalog::test_catalog::with_catalog(catalog.clone(), || setup.apply());
        crate::runtime::catalog::test_catalog::with_catalog(catalog, || {
            let cancel = CancelInstitutionalPaymentV1 {
                account_id: payer(),
                proposal_id: proposal.proposal_id,
                terms_hash: proposal.terms_hash,
            };
            {
                let mut attempt = block.transaction();
                assert!(cancel.clone().execute(&actor(21), &mut attempt).is_err());
                let mut wrong = cancel.clone();
                wrong.terms_hash = Hash::new(b"other consent");
                assert!(wrong.execute(&payer(), &mut attempt).is_err());
                // Failed direct attempts never publish their disposable overlay.
            }
            let balances: BTreeMap<_, _> = block
                .world
                .assets
                .iter()
                .map(|(id, balance)| (id.clone(), balance.as_ref().clone()))
                .collect();
            let instructions = vec![InstructionBox::from(cancel)];
            let instructions_hash = iroha_crypto::HashOf::new(&instructions);
            let nonce = MultisigProposalNonce::new([31; 32]).unwrap();
            let occurrence =
                MultisigProposalId::derive(&proposal.terms.network_id, &payer(), &nonce);
            let propose: InstructionBox =
                MultisigPropose::new(payer(), nonce, instructions, None).into();
            let approve: InstructionBox =
                MultisigApprove::new(payer(), occurrence, instructions_hash).into();
            let mut original_maker_outcome = None;
            for (index, (seed, instruction)) in
                [(21, propose), (21, approve.clone()), (22, approve)]
                    .into_iter()
                    .enumerate()
            {
                // Each distinct signed entrypoint owns its own overlay and immutable outcome.
                // Reusing the payout fixture's call hash would wrongly join maker and checker.
                let signed =
                    signed_admission(proposal.terms.network_id, START, seed, instruction.clone());
                let entrypoint_hash: Hash = signed.hash_as_entrypoint().into();
                let mut attempt = block.transaction_for_fastpq_testing(entrypoint_hash);
                service_admit(&signed, &mut attempt).unwrap();
                crate::executor::Executor::Initial
                    .execute_instruction(&mut attempt, &actor(seed), &instruction)
                    .unwrap();
                service_finalize(&mut attempt).unwrap();
                assert!(attempt.institutional_fee_execution.is_none());
                attempt.apply();
                let retained = block
                    .world
                    .institutional_fee_proposals_v1
                    .get(&(payer(), proposal.proposal_id.into()))
                    .unwrap();
                if index < 2 {
                    assert_eq!(
                        retained, &proposal,
                        "maker replay cannot authorize cancellation"
                    );
                } else {
                    assert_eq!(retained.status, InstitutionalFeeProposalStatusV1::Canceled);
                }
                if index > 0 {
                    let outcome_key =
                        crate::smartcontracts::isi::multisig::multisig_approval_outcome_state_key(
                            *entrypoint_hash.as_ref(),
                            &payer(),
                            &occurrence,
                        );
                    let bytes = block
                        .world
                        .smart_contract_state
                        .get(&outcome_key)
                        .unwrap()
                        .clone();
                    let outcome =
                        norito::decode_from_bytes::<MultisigApprovalOutcomeV1>(&bytes).unwrap();
                    assert_eq!(outcome.entrypoint_hash, *entrypoint_hash.as_ref());
                    assert_eq!(outcome.proposal_id, occurrence);
                    assert_eq!(outcome.instructions_hash, instructions_hash);
                    if index == 1 {
                        assert_eq!(outcome.status, MultisigApprovalOutcomeStatusV1::NotExecuted);
                        original_maker_outcome = Some((outcome_key, bytes));
                    } else {
                        assert_eq!(outcome.status, MultisigApprovalOutcomeStatusV1::Executed);
                        let (maker_key, maker_bytes) = original_maker_outcome.as_ref().unwrap();
                        assert_ne!(&outcome_key, maker_key);
                        assert_eq!(
                            block.world.smart_contract_state.get(maker_key),
                            Some(maker_bytes),
                            "checker completion must preserve the maker's immutable nonexecution outcome"
                        );
                    }
                }
                assert!(
                    block
                        .world
                        .institutional_fee_receipts_v1
                        .iter()
                        .next()
                        .is_none()
                );
                assert!(
                    block
                        .world
                        .institutional_fee_heads_v1
                        .iter()
                        .next()
                        .is_none()
                );
                assert_eq!(
                    block
                        .world
                        .assets
                        .iter()
                        .map(|(id, balance)| (id.clone(), balance.as_ref().clone()))
                        .collect::<BTreeMap<_, _>>(),
                    balances,
                    "every cancellation phase has no principal or fee effects"
                );
            }
        });
    });
}

#[test]
fn insufficient_exact_fee_discards_principal_approval_and_receipt_overlay() {
    crate::retail_fee_tests::fixture_block(START, |block, policy| {
        let source = AssetId::new(policy.ds_asset_id.clone(), payer());
        let mut setup = block.transaction();
        let mut retained = None;
        with_candidate(&mut setup, &policy, |stx| {
            **stx
                .world
                .asset_or_insert_exact(&source, Quantity::zero())
                .unwrap() = "1.00".parse().unwrap();
            retained = Some((
                create(stx, &policy),
                crate::runtime::release_catalog().unwrap().clone(),
            ));
        });
        let (proposal, catalog) = retained.unwrap();
        // Apply under the same qualified fixture catalog, then release the setup borrow
        // before opening the distinct attempted execution overlay on this block.
        crate::runtime::catalog::test_catalog::with_catalog(catalog.clone(), || setup.apply());
        crate::runtime::catalog::test_catalog::with_catalog(catalog, || {
            let destination = AssetId::new(policy.ds_asset_id.clone(), actor(21));
            let before_destination = block
                .world
                .assets
                .get(&destination)
                .map(|v| v.as_ref().clone());
            {
                let instruction = approval(&proposal);
                let signed = signed_admission(
                    proposal.terms.network_id,
                    START,
                    22,
                    instruction.clone().into(),
                );
                let mut attempt =
                    block.transaction_for_fastpq_testing(signed.hash_as_entrypoint().into());
                service_admit(&signed, &mut attempt).unwrap();
                instruction.execute(&actor(22), &mut attempt).unwrap();
                assert!(
                    attempt.world.assets.get(&source).is_none(),
                    "principal consumed the available balance in the disposable overlay"
                );
                assert!(
                    service_finalize(&mut attempt).is_err(),
                    "the exact original fee cannot be waived or reassessed"
                );
                assert!(
                    attempt
                        .world
                        .institutional_fee_receipts_v1
                        .iter()
                        .next()
                        .is_none()
                );
                assert!(
                    attempt
                        .world
                        .institutional_fee_heads_v1
                        .iter()
                        .next()
                        .is_none()
                );
                assert_ne!(
                    attempt
                        .world
                        .institutional_fee_proposals_v1
                        .get(&(payer(), proposal.proposal_id.into()))
                        .unwrap()
                        .status,
                    InstitutionalFeeProposalStatusV1::Executed
                );
            }
            assert_eq!(
                block.world.assets.get(&source).unwrap().as_ref(),
                &"1.00".parse::<Quantity>().unwrap()
            );
            assert_eq!(
                block
                    .world
                    .assets
                    .get(&destination)
                    .map(|v| v.as_ref().clone()),
                before_destination
            );
            assert_eq!(
                block
                    .world
                    .institutional_fee_proposals_v1
                    .get(&(payer(), proposal.proposal_id.into()))
                    .unwrap(),
                &proposal,
                "original approvals and exact consent survive rollback"
            );
            assert!(
                block
                    .world
                    .institutional_fee_receipts_v1
                    .iter()
                    .next()
                    .is_none()
            );
            assert!(
                block
                    .world
                    .institutional_fee_heads_v1
                    .iter()
                    .next()
                    .is_none()
            );
        });
    });
}

#[test]
fn selected_services_preserve_original_retail_history_and_reward_claim_then_settle_it() {
    use iroha_data_model::validation_fee::RetailFeeAccountStateV1;
    use iroha_model_base::topology::LaneId;
    let now = START + 30 * 86_400_000 + 14 * 86_400_000;
    crate::retail_fee_tests::fixture(now, |stx, policy| {
        // Complete native account registration before capturing the transition's originals.
        // Registration legitimately appends beneficiary/history rows; activation must not.
        register_payer(stx, &policy);
        let owner = actor(3);
        let source = AssetId::new(policy.ds_asset_id.clone(), owner.clone());
        let record =
            RetailFeeAccountStateV1::enroll(owner.clone(), 1_793_451_600_000, 10_000).unwrap();
        crate::retail_fee::write_account(&mut stx.world, &record).unwrap();
        **stx
            .world
            .asset_or_insert_exact(&source, Quantity::zero())
            .unwrap() = "100.00".parse().unwrap();
        let claim = crate::validation_fee_rewards::seed_automatic_claim_for_testing(
            stx,
            &owner,
            10_000_000_000,
            20_000_000_000,
        );
        let original_rows: BTreeMap<_, _> = stx
            .world
            .smart_contract_state
            .iter()
            .filter(|(key, _)| {
                crate::retail_fee::is_reserved_state_key(key)
                    || crate::validation_fee_rewards::is_reserved_state_key(key)
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let original_policy =
            crate::retail_fee::policy_at(&stx.world, stx.block_height(), now).unwrap();
        let original_balance = stx.world.assets.get(&source).unwrap().as_ref().clone();
        with_candidate_selection(stx, |stx| {
            let rows: BTreeMap<_, _> = stx
                .world
                .smart_contract_state
                .iter()
                .filter(|(key, _)| {
                    crate::retail_fee::is_reserved_state_key(key)
                        || crate::validation_fee_rewards::is_reserved_state_key(key)
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            assert_eq!(
                rows, original_rows,
                "original balance-time, unsettled earning month and claim bytes must not be rewritten"
            );
            assert_eq!(
                crate::retail_fee::policy_at(&stx.world, stx.block_height(), now).unwrap(),
                original_policy
            );
            assert_eq!(
                stx.world.assets.get(&source).unwrap().as_ref(),
                &original_balance
            );
            assert_eq!(
                crate::validation_fee_rewards::fee_reward_claim_plan(
                    &stx.world,
                    stx.block_height(),
                    &owner,
                    LaneId::SINGLE
                )
                .unwrap(),
                Some(claim.clone())
            );
            let retained = crate::retail_fee::account_state(&stx.world, &owner)
                .unwrap()
                .unwrap();
            crate::retail_fee::settle_idle_account(stx, &policy, retained).unwrap();
            service_finalize(stx).unwrap();
            let receipts = crate::retail_fee::receipts(&stx.world, &owner, None, 100).unwrap();
            assert!(
                !receipts.is_empty(),
                "the original elapsed earning month still settles under its frozen algorithm"
            );
            for receipt in receipts {
                assert_eq!(receipt.policy_revision, policy.policy_version);
                assert_eq!(receipt.policy_hash, policy.policy_hash().unwrap());
            }
            let prepared = crate::validation_fee_rewards::prepare_fee_reward_claim(
                stx,
                &owner,
                LaneId::SINGLE,
                &claim,
            )
            .unwrap();
            crate::validation_fee_rewards::claim_fee_rewards(stx, prepared).unwrap();
            service_finalize(stx).unwrap();
            assert!(
                crate::validation_fee_rewards::fee_reward_claim_plan(
                    &stx.world,
                    stx.block_height(),
                    &owner,
                    LaneId::SINGLE
                )
                .unwrap()
                .is_none(),
                "exact original claim completed once"
            );
            assert!(
                crate::retail_fee::account_state(&stx.world, &payer())
                    .unwrap()
                    .is_none(),
                "institutional selection does not enroll or rewrite retail state"
            );
        });
    });
}

#[test]
fn separate_component_blocks_preserve_exact_24_hour_consent_and_month_cutoff() {
    let month_end = iroha_data_model::validation_fee::honiara_month_bounds(START)
        .unwrap()
        .1;
    // These are independent native State blocks over committed component World overlays.
    // They do not claim Parliament activation or certified monetary finality.
    for (proposed_at, checked_at, succeeds) in [
        (START, START + 6 * 3_600_000, true),
        (
            START,
            START + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS - 1,
            true,
        ),
        (START, START + INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS, false),
        (month_end - 3_600_000, month_end - 1, true),
        (month_end - 3_600_000, month_end, false),
    ] {
        crate::validation_fee::tests::with_validation_fee_payout_component_root(
            |state, deployer, code, code_hash| {
                let header = |height, time| {
                    iroha_data_model::block::BlockHeader::new(
                        NonZeroU64::new(height).unwrap(),
                        state.view().latest_block_hash(),
                        None,
                        time,
                        0,
                    )
                };
                let mut first = state.block(header(200_000, proposed_at));
                let mut setup = first.transaction();
                let policy = crate::retail_fee_tests::install_retail_policy_fixture(
                    &mut setup, deployer, code, code_hash,
                );
                let source = AssetId::new(policy.ds_asset_id.clone(), payer());
                let mut original = None;
                with_candidate(&mut setup, &policy, |stx| {
                    **stx
                        .world
                        .asset_or_insert_exact(&source, Quantity::zero())
                        .unwrap() = "2.00".parse().unwrap();
                    original = Some((
                        create(stx, &policy),
                        crate::runtime::release_catalog().unwrap().clone(),
                    ));
                });
                let (proposal, catalog) = original.unwrap();
                setup.apply();
                crate::runtime::catalog::test_catalog::with_catalog(catalog, || {
                    first.commit_world_overlay_for_testing().unwrap();
                    let mut second = state.block(header(200_001, checked_at));
                    {
                        let instruction = approval(&proposal);
                        let signed = signed_admission(
                            proposal.terms.network_id,
                            checked_at,
                            22,
                            instruction.clone().into(),
                        );
                        let mut attempt = second
                            .transaction_for_fastpq_testing(signed.hash_as_entrypoint().into());
                        service_admit(&signed, &mut attempt).unwrap();
                        let result = instruction.execute(&actor(22), &mut attempt);
                        if succeeds {
                            result.unwrap();
                            service_finalize(&mut attempt).unwrap();
                            let receipt = attempt
                                .world
                                .institutional_fee_receipts_v1
                                .get(&(payer(), 1))
                                .unwrap();
                            assert_eq!(receipt.terms, proposal.terms);
                            assert_eq!(receipt.collected_minor_units, 10);
                            assert_eq!(
                                attempt.world.assets.get(&source).unwrap().as_ref(),
                                &"0.90".parse::<Quantity>().unwrap()
                            );
                            attempt.apply();
                        } else {
                            assert!(
                                result.is_err(),
                                "approval at the exact consent deadline must fail"
                            );
                            assert!(attempt.institutional_fee_execution.is_none());
                        }
                    }
                    let retained = second
                        .world
                        .institutional_fee_proposals_v1
                        .get(&(payer(), proposal.proposal_id.into()))
                        .unwrap();
                    assert_eq!(retained.terms, proposal.terms);
                    if succeeds {
                        assert_eq!(retained.status, InstitutionalFeeProposalStatusV1::Executed);
                    } else {
                        assert_eq!(retained, &proposal);
                        assert!(
                            second
                                .world
                                .institutional_fee_receipts_v1
                                .iter()
                                .next()
                                .is_none()
                        );
                        assert_eq!(
                            second.world.assets.get(&source).unwrap().as_ref(),
                            &"2.00".parse::<Quantity>().unwrap()
                        );
                    }
                });
            },
        );
    }
}
