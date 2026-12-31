//! E1.3. Exercise the signed fee meter, prepared writes and historical replay.
//! The component fixture starts after fee admission and does not charge a fee.

use super::*;
use crate::executor::ExecutionFeeExemption::{Charged, Exempt, ExemptOnSuccess};
use iroha_data_model::{
    governance::economics::read_frame,
    isi::InstructionBox,
    nexus::{
        FeeSponsorAssetBudget, FeeSponsorEligibility, FeeSponsorNativeInstructionSelector,
        FeeSponsorProgramId, FeeSponsorProgramRevision, FeeSponsorProgramRevisionKey,
        FeeSponsorRule, FeeSponsorRuleEffect, FeeSponsorRuleSelector,
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use state_execution::{at, dispatch, fixture};

fn archived_revision(
    m: &MandateV1,
    id: &FeeSponsorProgramRevisionKey,
) -> FeeSponsorProgramRevision {
    let revision = FeeSponsorProgramRevision {
        program_id: id.program_id.clone(),
        revision: id.revision,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "filings".parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![FeeSponsorRuleSelector::NativeInstruction(
                FeeSponsorNativeInstructionSelector {
                    wire_id: ExecuteEconomicOperationV1::WIRE_ID.to_owned(),
                    asset_definition_id: None,
                },
            )],
        }],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id: m.currency.asset.clone(),
            per_transaction: Quantity::from(10_u32),
            per_block: Quantity::from(10_u32),
            per_program_epoch: Quantity::from(10_u32),
            per_beneficiary_epoch: Quantity::from(10_u32),
            reserve_floor: Quantity::zero(),
            epoch_length_blocks: std::num::NonZeroU64::new(10).unwrap(),
        }],
    };
    revision.validate().unwrap();
    revision
}

#[test]
fn signed_filing_fee_sponsor_is_bound_only_for_the_admitted_body_and_replayed_after_closure() {
    let (state, m) = fixture(setup().0, Mintable::Not);
    let network = state.network_id_ref();
    let mut replay = Replay::new(&m, 9).unwrap();
    let mut actions = vec![(m.manager.clone(), ActionV1::FundAdministration)];
    let command = |a: CivicActionV1| ActionV1::Civic(frame(&a).unwrap());
    for i in 10..=15 {
        let mut holder = officer(i);
        if i == 15 {
            holder.group = officer(22).group; // sponsor controls the agenda
        }
        let row = AccreditationV1 {
            holder,
            subject: [i; 32],
            evidence: [i; 32],
            service_eligible: false,
            completed_services: 0,
            delegate: None,
            valid_through: 100,
        };
        actions.extend([
            (actor(20), command(CivicActionV1::Accredit(row.clone()))),
            (actor(i), command(CivicActionV1::Accept(row.clone()))),
            (actor(21), command(CivicActionV1::Confirm(row))),
        ]);
    }
    for (who, action) in actions {
        let op = request(&m, replay.book.revision, action);
        dispatch(&state, 10, &who, &op).unwrap();
        let view = state.view();
        let world = view.world();
        let result = receipt(world, op.operation).unwrap().unwrap();
        let key = entry_key(m.facility, replay.book.entries + 1);
        let entry: Entry = decode(world.economic_records().get(&key).unwrap()).unwrap();
        replay.verify(world, network, &m, &entry, &result).unwrap();
    }
    let filing = FilingV1 {
        principal: actor(10),
        speaker: actor(11),
        borrower: actor(10),
        underwriter: actor(12),
        custodian: actor(13),
        attestor: actor(14),
        evidence: [55; 32],
    };
    let op = request(
        &m,
        replay.book.revision,
        command(CivicActionV1::Petition(PetitionCommandV1 {
            case: digest(&filing).unwrap(),
            step: PetitionStepV1::File(Box::new(filing)),
        })),
    );
    let id = FeeSponsorProgramRevisionKey::new(
        FeeSponsorProgramId::new(actor(15), "petitions".parse().unwrap()),
        3,
    );
    let sponsor = FeePaymentIntent::sponsor(id.program_id.clone(), id.revision, vec![], None);
    let signed = |intent| {
        let instruction: InstructionBox = ExecuteEconomicOperationV1::new(&op).unwrap().into();
        TransactionBuilder::new(*network, actor(10), intent)
            .with_instructions([instruction])
            .sign(KeyPair::from_seed(vec![10; 32], Algorithm::Ed25519).private_key())
    };
    let mut block = at(&state, 11);
    let decision = |p: &Prepared| {
        read_frame::<CivicReceiptV1>(p.receipt.civic.as_deref().unwrap())
            .unwrap()
            .petition
            .unwrap()
            .refusal
    };
    for (payment, exemption) in [
        (FeePaymentIntent::authority(vec![], None), Charged),
        (sponsor.clone(), Exempt),
        (sponsor.clone(), ExemptOnSuccess),
    ] {
        let mut tx = block.transaction();
        let body = signed(payment);
        tx.current_tx_hash = Some(body.hash());
        tx.begin_execution_fee_meter(&body, 1, exemption).unwrap();
        assert!(tx.admitted_fee_sponsor().unwrap().is_none());
        assert_eq!(
            decision(&prepare(&tx, &actor(10), &op).unwrap()),
            Some(R::Capacity)
        );
    }
    let mut tx = block.transaction();
    let body = signed(sponsor);
    tx.begin_execution_fee_meter(&body, 1, Charged).unwrap();
    assert!(matches!(prepare(&tx, &actor(10), &op), Err(R::Evidence)));
    tx.current_tx_hash = Some(body.hash());
    let prepared = prepare(&tx, &actor(10), &op).unwrap();
    assert_eq!(decision(&prepared), Some(R::Conflict));
    tx.close_execution_fee_meter();
    assert!(tx.admitted_fee_sponsor().unwrap().is_none());
    let written = |name: String| {
        prepared
            .writes
            .iter()
            .find(|(k, _)| *k == name)
            .unwrap()
            .1
            .as_slice()
    };
    let entry: Entry = decode(written(entry_key(m.facility, replay.book.entries + 1))).unwrap();
    assert_eq!(
        entry.observation.as_ref().unwrap().filing_sponsor.as_ref(),
        Some(&id)
    );
    let receipt = &prepared.receipt;
    let world = &mut *tx.world;
    assert_eq!(
        replay.verify(world, network, &m, &entry, receipt),
        Err(R::Evidence)
    );
    // After closure only the immutable revision is required, never present
    // enrollment, a funded vault or re-activation of the original program.
    world
        .fee_sponsor_program_revisions
        .insert(id.clone(), archived_revision(&m, &id));
    let mut stripped = entry.clone();
    stripped.observation.as_mut().unwrap().filing_sponsor = None;
    assert_eq!(
        replay.verify(world, network, &m, &stripped, receipt),
        Err(R::Evidence)
    );
    replay.verify(world, network, &m, &entry, receipt).unwrap();
    let restored: CivicStateV1 = decode(written(key("civic", m.facility))).unwrap();
    restored.validate().unwrap();
    assert_eq!(replay.civic, Some(restored));
}
