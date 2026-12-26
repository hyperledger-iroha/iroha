//! Synthetic certified fee windows. The signatures and signed caps are real.

use super::*;
use iroha_data_model::{
    isi::{InstructionBox, staking::BondPublicLaneStake},
    nexus::{
        DelegationContract, PublicLaneMonetaryBondV1, PublicLaneMonetaryPlanV1,
        PublicLaneMonetaryPreconditionV1,
    },
};
use iroha_model_base::peer::PeerId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BondCase {
    Paid,
    Overage,
    Included,
    MissingBond,
    MissingTransfer,
    DifferentAssessment,
    InactivePrice,
    ExpiredAssessment,
    ExpiredTransaction,
    WrongPayment,
    WrongPaymentAsset,
    WrongAuthority,
    WrongStaker,
    MissingConsent,
    ExpiredPlan,
    WrongPrincipal,
    WrongQuote,
    MissingBurn,
    WrongBurnAsset,
    Rejected,
}

pub(super) fn payment_with_bond(
    case: BondCase,
    policy: &ValidationFeePolicyV1,
    at: u64,
    request: RetailFeeQuoteRequestV1,
    mut assessment: RetailFeeAssessmentV1,
) -> (SignedTransaction, RetailFeeAssessmentV1) {
    let custody = &policy.reward_custody;
    let staker = if case == BondCase::WrongStaker {
        account(5)
    } else {
        account(6)
    };
    let mut terms = Metadata::default();
    // Verify successful payments under both the original capped terms and
    // the commission-only terms used by the overage case.
    if case == BondCase::Paid {
        terms.insert(
            DelegationContract::LIMIT.parse().unwrap(),
            2_000_000_000_u64,
        );
    }
    if case != BondCase::MissingConsent {
        terms.insert(DelegationContract::COMMISSION.parse().unwrap(), 100_u32);
    }
    let mut instructions = Vec::<InstructionBox>::new();
    if case != BondCase::MissingBond {
        let monetary_plan = PublicLaneMonetaryPlanV1 {
            network_scope: PublicLaneMonetaryScopeV1::Network(policy.network_id),
            valid_until_height: if case == BondCase::ExpiredPlan {
                15
            } else {
                16
            },
            source_asset: AssetId::new(custody.xor_asset_id.clone(), staker.clone()),
            destination_asset: AssetId::new(custody.xor_asset_id.clone(), account(9)),
            amount: Quantity::one(),
            precondition: PublicLaneMonetaryPreconditionV1::Bond(PublicLaneMonetaryBondV1 {
                activation_height: 1,
                peer_id: PeerId::new(keypair(1).public_key().clone()),
            }),
        };
        instructions.push(
            BondPublicLaneStake {
                lane_id: custody.validator_lane_id,
                validator: account(1),
                staker,
                amount: if case == BondCase::WrongPrincipal {
                    2_u32.into()
                } else {
                    Quantity::one()
                },
                metadata: terms,
                monetary_plan,
            }
            .into(),
        );
    }
    if case != BondCase::MissingTransfer {
        let payment_asset = if case == BondCase::WrongPaymentAsset {
            &custody.xor_asset_id
        } else {
            &policy.ds_asset_id
        };
        for leg in request.transfers {
            instructions.push(
                Transfer::asset_quantity(
                    AssetId::new(payment_asset.clone(), request.account_id.clone()),
                    if case == BondCase::WrongPayment {
                        2_u32.into()
                    } else {
                        Quantity::one()
                    },
                    leg.destination_account_id,
                )
                .into(),
            );
        }
    }
    match case {
        BondCase::Included => assessment.fee_minor = 0,
        BondCase::ExpiredAssessment => assessment.expires_at_ms = at,
        BondCase::WrongQuote => assessment.fee_minor -= 1,
        _ => {}
    }
    let mut metadata = Metadata::default();
    metadata.insert(
        RETAIL_FEE_ASSESSMENT_METADATA_KEY.parse().unwrap(),
        Json::new(assessment.clone()),
    );
    let currency = if case == BondCase::WrongBurnAsset {
        policy.ds_asset_id.clone()
    } else {
        custody.xor_asset_id.clone()
    };
    let signer = if case == BondCase::WrongAuthority {
        5
    } else {
        6
    };
    let mut tx = TransactionBuilder::new(
        policy.network_id,
        account(signer),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                currency,
                Quantity::one(),
            )],
            None,
        ),
    );
    tx.set_creation_time(Duration::from_millis(at - 1));
    if case == BondCase::ExpiredTransaction {
        tx.set_creation_time(Duration::from_millis(at - 2));
        tx.set_ttl(Duration::from_millis(1));
    }
    let tx = tx
        .with_metadata(metadata)
        .with_instructions(instructions)
        .sign(keypair(signer).private_key());
    (tx, assessment)
}

pub(super) fn payment_result(
    tx: &SignedTransaction,
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    case: BondCase,
) -> TransactionResult {
    let mut result = TransactionResult::from(if case == BondCase::Rejected {
        Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted("rejected payment".into()),
        ))
    } else {
        Ok(vec![])
    });
    if case != BondCase::MissingBurn {
        let asset = tx.fee_payment_intent().charge_limits()[0]
            .asset_definition_id
            .clone();
        result.set_nexus_fee_receipt(Some(authority_burn(
            tx,
            asset,
            binding.validator_lane_id,
            16,
        )));
    }
    result
}

#[test]
fn signed_bond_and_overage_qualify_before_conversion_with_trusted_opening_pricing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (proof, anchor) = funded_window(Revenue::Bond(BondCase::Overage), Fees::None);
    let (proof, anchor) = fixture::advance_opening(&proof, &anchor);
    assert_eq!(proof.blocks.len(), 2);
    let mut args = pinned_inputs(&root, &proof, &anchor);
    assert!(!run(args.clone()).unwrap().contains(STAKING_FEES_CHECK));
    args.push("--require-staking-fees".into());
    let output = run(args.clone()).unwrap();
    assert!(output.contains(STAKING_FEES_CHECK));
    assert!(output.contains("\"receipt_inclusion\""));
    for absent in [
        "conversion_inclusion",
        "allocation_inclusion",
        "claim_inclusion",
        "original_signed_reference_reports",
    ] {
        assert!(!output.contains(&format!("\"{absent}\"")), "{absent}");
    }
    assert!(!output.contains(STAKING_FUNDING_CHECK));
    assert!(!output.contains(STAKING_CLAIMS_CHECK));
    args.push("--require-staking-funding".into());
    assert!(run(args).unwrap_err().contains("verified collections"));
}

#[test]
fn institutional_bond_and_funding_checks_compose_and_exclude_opening_payments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (proof, anchor) = funded_window(Revenue::Bond(BondCase::Paid), Fees::All);
    let mut args = pinned_inputs(&root, &proof, &anchor);
    args.push("--require-staking-funding".into());
    args.push("--require-staking-fees".into());
    let verified: norito::json::Value = norito::json::from_str(&run(args).unwrap()).unwrap();
    for check in [
        STAKING_FEES_CHECK,
        STAKING_CLAIMS_CHECK,
        STAKING_REPLAY_CHECK,
        STAKING_FUNDING_CHECK,
        STAKING_BURNS_CHECK,
    ] {
        assert_eq!(verified["checks"][check].as_bool(), Some(true));
    }
    let (proof, anchor) = fixture::advance_opening(&proof, &anchor);
    let (proof, anchor) = fixture::advance_opening(&proof, &anchor);
    let mut args = pinned_inputs(&root, &proof, &anchor);
    args.push("--require-staking-fees".into());
    assert!(run(args).unwrap_err().contains("signed staking bond"));
}

#[test]
fn staking_fee_check_requires_the_same_successful_bond_payment_and_authority_burn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for case in [
        BondCase::Included,
        BondCase::MissingBond,
        BondCase::MissingTransfer,
        BondCase::DifferentAssessment,
        BondCase::InactivePrice,
        BondCase::ExpiredAssessment,
        BondCase::ExpiredTransaction,
        BondCase::WrongPayment,
        BondCase::WrongPaymentAsset,
        BondCase::WrongAuthority,
        BondCase::WrongStaker,
        BondCase::MissingConsent,
        BondCase::ExpiredPlan,
        BondCase::WrongPrincipal,
        BondCase::WrongQuote,
        BondCase::MissingBurn,
        BondCase::WrongBurnAsset,
        BondCase::Rejected,
    ] {
        let (proof, anchor) = funded_window(Revenue::Bond(case), Fees::None);
        let mut args = pinned_inputs(&root, &proof, &anchor);
        assert!(!run(args.clone()).unwrap().contains(STAKING_FEES_CHECK));
        args.push("--require-staking-fees".into());
        let error = run(args).unwrap_err();
        assert!(error.contains("signed staking bond"), "{case:?}: {error}");
    }
}
