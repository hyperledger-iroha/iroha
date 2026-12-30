//! C4–C6 arithmetic, state-machine and authority controls.

use super::*;
use iroha_data_model::governance::{
    anonymous_ballot::{
        BallotOutcomeV1, Digest512, ParliamentCandidateTestingPolicyV1, ParliamentDecisionRuleV1,
        ParliamentNetworkBootstrapV1,
    },
    economics::{
        authority::{EconomicFindingsV1, EconomicMotionV1},
        sample_mandate,
    },
    types::{GovernanceExpectedHeadAbsentV1, GovernanceExpectedHeadPresentV1},
};

pub(crate) fn example() -> EconomicProposalV1 {
    let mandate = sample_mandate();
    let mut recusals: Vec<_> = mandate.roles().into_iter().cloned().collect();
    recusals.sort_unstable();
    EconomicProposalV1 {
        stage: EconomicStageV1::FirstAssembly,
        motion: EconomicMotionV1 {
            proposer: mandate.manager.clone(),
            root: mandate.root,
            facility: mandate.facility,
            action: EconomicActionV1::Grant,
            mandate: norito::encode_canonical(&mandate).unwrap(),
            recusals,
            findings: EconomicFindingsV1 {
                rules: [1; 32],
                agenda: [2; 32],
                interests: [3; 32],
                review: [4; 32],
                coordination: [5; 32],
                coverage_and_loss: [6; 32],
                custody_and_markets: [7; 32],
                conflicts_and_appeals: [8; 32],
            },
            constitution: Some(ConstitutionalTermsV1 {
                disposition: [9; 32],
                funded_alternative: [10; 32],
                challenges: [11; 32],
                electorate_review: [12; 32],
                electorate: [13; 32],
                interval_ms: 100,
                notice_ms: 20,
            }),
            required_upgrade: None,
        },
    }
}

#[test]
fn c4_strict_margin_full_pipeline_and_emergency_threshold() {
    let proposal = ProposalKind::EconomicMandate(Box::new(example()));
    let (tier, bodies) =
        crate::smartcontracts::isi::parliament_anonymous::anonymous_pipeline_v1(&proposal);
    assert_eq!(tier, RiskTierV1::Constitutional);
    assert_eq!(bodies, PARLIAMENT_BODIES_V1);
    assert!(super::super::parliament_anonymous::supports_production_effect(&proposal));
    let tally = |risk, seats, yes, no| {
        ParliamentDecisionRuleV1::V1
            .decide(ParliamentBody::PolicyJury, risk, seats, yes, no, 0)
            .unwrap()
    };
    for (yes, no, confirm) in [
        (11, 10, true),
        (11, 9, false),
        (21, 19, false),
        (70, 30, false),
    ] {
        let d = tally(tier, u16::try_from(yes + no).unwrap(), yes, no);
        assert_eq!(d.outcome, BallotOutcomeV1::Approved);
        assert_eq!(d.narrow, confirm);
    }
    assert_eq!(tally(tier, 21, 13, 0).outcome, BallotOutcomeV1::NoQuorum);
    assert_eq!(
        tally(RiskTierV1::Emergency, 21, 13, 8).outcome,
        BallotOutcomeV1::Rejected
    );
    assert_eq!(
        tally(RiskTierV1::Emergency, 21, 14, 7).outcome,
        BallotOutcomeV1::Approved
    );
}

#[test]
fn c5_one_assembly_early_second_or_changed_annex_never_suffices() {
    let mut one = example();
    one.motion.action = EconomicActionV1::Terminate;
    let mut two = one.clone();
    two.stage = EconomicStageV1::SecondAssembly(GovernanceAttemptId::new([1; 32]));
    let mut voters = one.clone();
    voters.stage = EconomicStageV1::CitizenAssent(GovernanceAttemptId::new([2; 32]));
    assert!(!one.stage.final_stage() && !two.stage.final_stage());
    assert_eq!(previous_stage(&two, &one, 20, 119), Err(RefusalV1::Pending));
    assert_eq!(
        previous_stage(&two, &one, u64::MAX, u64::MAX),
        Err(RefusalV1::Overflow)
    );
    assert_eq!(previous_stage(&two, &one, 20, 120), Ok(()));
    assert_eq!(
        previous_stage(&voters, &one, 20, 500),
        Err(RefusalV1::Unauthorized)
    );
    assert_eq!(
        previous_stage(&voters, &two, 150, 169),
        Err(RefusalV1::Pending)
    );
    assert_eq!(previous_stage(&voters, &two, 150, 170), Ok(()));
    assert!(voters.stage.final_stage());
    voters.motion.mandate = norito::encode_canonical(&MandateV1 {
        annex: [85; 32],
        ..sample_mandate()
    })
    .unwrap();
    assert_eq!(
        previous_stage(&voters, &two, 150, 170),
        Err(RefusalV1::Stale)
    );
}

#[test]
fn c5_missing_citizen_and_unverified_predecessor_fail_closed() {
    let mut first = example();
    let citizens = first.motion.recusals.clone();
    let c = first.motion.constitution.as_mut().unwrap();
    c.electorate = ConstitutionalTermsV1::electorate_digest(&citizens).unwrap();
    assert_eq!(check_electorate(c, &citizens).unwrap(), 5);
    assert!(check_electorate(c, &citizens[..4]).is_err());
    assert!(check_electorate(c, &citizens[..2]).is_err());
    let world = crate::state::World::default();
    let view = world.view();
    let m = sample_mandate();
    let read = |id| producer_finance::mandate(&view, id);
    assert_eq!(check_recusals(read, &first, &m), Ok(()));
    let mut edited = first.clone();
    edited
        .motion
        .recusals
        .push(iroha_test_samples::ALICE_ID.clone());
    edited.motion.recusals.sort();
    assert_eq!(check_recusals(read, &edited, &m), Err(RefusalV1::Conflict));
    let mut available = citizens;
    filter_candidates(&view, &first, &mut available).unwrap();
    assert!(available.is_empty());
    let head = GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
        subject_id: [20; 32],
    });
    assert!(predecessor(&view, &first, head, 10).unwrap().is_none());
    first.stage = EconomicStageV1::SecondAssembly(GovernanceAttemptId::new([99; 32]));
    assert!(matches!(
        predecessor(&view, &first, head, 500),
        Err(RefusalV1::Evidence)
    ));
    assert!(upgrade_refusal(&view, GovernanceAttemptId::new([99; 32])).is_none());
    let auth = AuthorizationV1 {
        attempt: GovernanceAttemptId::new([99; 32]),
        root: m.root,
        facility: m.facility,
        sequence: 1,
        predecessor: None,
        action: EconomicActionV1::Grant,
        certificate: [3; 32],
        activated_at: 100,
        mandate: m.id().unwrap(),
    };
    assert_eq!(
        check_authorization(&view, &auth, &m),
        Err(RefusalV1::Evidence)
    );
}

#[test]
fn c6_replayed_head_candidate_bootstrap_and_unqualified_purposes_are_refused() {
    for purpose in [
        ParliamentBallotPurposeV1::CandidateTesting(
            ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
        ),
        ParliamentBallotPurposeV1::NetworkBootstrap(ParliamentNetworkBootstrapV1::taira_v1(
            [4; 32],
        )),
        ParliamentBallotPurposeV1::Qualified(Digest512::new([0; 64])),
    ] {
        assert!(!qualified(&purpose));
    }
    let mut m = sample_mandate();
    let head = GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
        subject_id: [20; 32],
    });
    assert!(head_matches(head, &m));
    let current = m.id().unwrap();
    let current_head = GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
        subject_id: [20; 32],
        version: 1,
        head_root: current,
    });
    assert!(!head_matches(current_head, &m));
    m.predecessor = Some(current);
    m.sequence = 2;
    assert!(head_matches(current_head, &m));
    m.sequence = 3;
    assert!(!head_matches(current_head, &m));
    m.sequence = 2;
    m.predecessor = Some([71; 32]);
    assert!(!head_matches(current_head, &m));
}

#[test]
fn c6_productive_grant_requires_network_xor_and_selection() {
    use crate::state::World;
    use EconomicActionV1::{Amend, Grant, Resume, Suspend, Terminate, Transfer};
    use iroha_data_model::{
        Registrable,
        account::Account,
        asset::{AssetBalancePolicy, AssetDefinition, Mintable},
        parameter::{Parameter, system::SumeragiNposParameters},
    };
    use iroha_primitives::numeric::NumericSpec;
    use iroha_test_samples::ALICE_ID;

    let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
    let mut mandate = sample_mandate();
    assert!(!selected(world.view().runtime_selection()));
    currency(&world.view(), &mandate, Grant).unwrap();
    for funding in [FundingV1::Purchase, FundingV1::Stabilization] {
        mandate.funding = funding;
        assert_eq!(loan_funding(funding), Err(RefusalV1::Unauthorized));
        assert!(currency(&world.view(), &mandate, Grant).is_err());
    }
    mandate.funding = FundingV1::Productive;
    assert!(currency(&world.view(), &mandate, Grant).is_err());
    mandate.currency.scale = 9;
    assert!(currency(&world.view(), &mandate, Grant).is_err());
    let policy = SumeragiNposParameters::default();
    let xor = policy.xor_asset_definition_id.clone();
    {
        let mut params = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut params,
            Parameter::Custom(policy.into_custom_parameter()),
            world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        params.commit();
    }
    let definition = AssetDefinition::new(
        xor.clone(),
        "XOR",
        NumericSpec::fractional(9),
        AssetBalancePolicy::Global,
        None,
    );
    world
        .asset_definitions
        .insert(xor.clone(), definition.clone().build(&ALICE_ID));
    assert!(currency(&world.view(), &mandate, Grant).is_err());
    mandate.currency.asset = xor.clone();
    currency(&world.view(), &mandate, Grant).unwrap();
    for mode in [
        Mintable::Not,
        Mintable::Once,
        Mintable::limited_from_u32(u32::MAX).unwrap(),
    ] {
        world.asset_definitions.insert(
            xor.clone(),
            definition.clone().with_mintable(mode).build(&ALICE_ID),
        );
        for action in [Grant, Amend, Resume, Transfer] {
            let error = currency(&world.view(), &mandate, action).unwrap_err();
            assert!(matches!(
                error,
                ExecutionAttemptError::Rejected(e) if e == invalid("Currency")
            ));
        }
        for action in [Suspend, Terminate] {
            currency(&world.view(), &mandate, action).unwrap();
        }
    }
    mandate.currency.scale = 8;
    assert!(currency(&world.view(), &mandate, Terminate).is_err());
}

#[test]
fn c6_lapsed_upgrade_cannot_authorize_a_motion() {
    use ChangeSetStatusV1 as S;
    assert_eq!(require_activation(None, 5), Err(RefusalV1::Pending));
    assert_eq!(
        require_activation(Some(S::Scheduled), 5),
        Err(RefusalV1::Pending)
    );
    assert_eq!(
        require_activation(Some(S::Activated(6)), 5),
        Err(RefusalV1::Pending)
    );
    assert_eq!(
        require_activation(Some(S::Lapsed(5)), 5),
        Err(RefusalV1::Expired)
    );
    assert_eq!(
        require_activation(Some(S::Cancelled(4)), 5),
        Err(RefusalV1::Closed)
    );
    assert_eq!(require_activation(Some(S::Activated(5)), 5), Ok(()));
}

#[test]
fn approval_binds_the_exact_mandate_and_certificate_and_still_requires_qualification() {
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::block::BlockHeader;
    use iroha_primitives::nonzero;

    let state = State::new(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    let mut m = sample_mandate();
    m.root = *tx.network_id().as_bytes();
    let authorization = AuthorizationV1 {
        root: m.root,
        facility: m.facility,
        sequence: m.sequence,
        mandate: m.id().unwrap(),
        predecessor: m.predecessor,
        action: EconomicActionV1::Grant,
        attempt: GovernanceAttemptId::new([90; 32]),
        certificate: [91; 32],
        activated_at: m.starts,
    };
    assert_unqualified_mandate_refused(&mut tx.world, &authorization, &m);
    assert_eq!(
        producer_finance::transaction_head(&tx.world, m.facility).unwrap(),
        None
    );
}

/// Both the unselected and selected service must refuse an unqualified mandate.
pub(crate) fn assert_unqualified_mandate_refused(
    world: &mut crate::state::WorldTransaction<'_, '_>,
    authorization: &AuthorizationV1,
    mandate: &MandateV1,
) {
    let approval = || ApprovedMandate {
        authorization,
        mandate,
    };
    let (certificate, terms) = approval().parts();
    assert_eq!(certificate, authorization);
    assert_eq!(terms, mandate);
    assert!(qualification::qualified_record().is_none());
    assert_eq!(
        producer_finance::enact(world, approval()),
        Err(RefusalV1::Unauthorized)
    );
}
