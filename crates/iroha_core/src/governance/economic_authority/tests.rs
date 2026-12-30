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

mod decision_examples;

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

fn campaign(mandate: &MandateV1) -> CivicPolicyV1 {
    use iroha_data_model::governance::economics::civic::*;

    let officer = |i: u8| OfficerV1 {
        account: AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![i; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        ),
        group: [i; 32],
    };
    let mut reviewers = vec![officer(23), officer(24)];
    reviewers.sort_unstable_by(|a, b| a.account.cmp(&b.account));
    CivicPolicyV1 {
        escrow: mandate.custody(),
        registrar: officer(20),
        auditor: officer(21),
        agenda: officer(22),
        reviewers,
        review_quorum: 2,
        threshold: 1,
        filing_interval: 3,
        filing_end: mandate.review,
        decision_blocks: 5,
        max_deferrals: 1,
        appeal_blocks: 6,
        completion_blocks: 32,
        investigation_cost: 30,
        investigation_treasury: officer(25),
        procedure: [42; 32],
        experiment: Some(ParticipationTermsV1 {
            campaign: [8; 32],
            cutoff: 11,
            slot: 19,
            maturity: 100,
            withdrawal_delay: 2,
            registration_floor: 10,
            election_floor: 10,
            tenure: 2,
            required_services: 1,
            backing_terms: [9; 32],
            invitations: 4,
            alternates: 0,
            cohort_floor: 2,
            costs: ServiceCostsV1 {
                time: 1,
                relief: 1,
                access: 1,
                travel: 1,
                translation: 1,
            },
            advance: 1,
            seal_from: 41,
            service_end: 51,
            erase_from: 54,
            panel: PanelRuleV1::Binding,
        }),
    }
}

fn restored_policy(block_ms: u64, pulse_blocks: u64) -> FrozenParliamentAttemptPolicyV1 {
    use iroha_data_model::governance::anonymous_ballot::{
        ParliamentBallotParametersV1, ParliamentLifecycleParametersV1,
    };

    let snapshot = FrozenParliamentAttemptPolicyV1::freeze_v1(
        &PARLIAMENT_BODIES_V1,
        &ParliamentLifecycleParametersV1::default(),
        Some(&ParliamentBallotParametersV1::default()),
        block_ms,
        pulse_blocks,
    )
    .unwrap();
    norito::decode_canonical(&norito::encode_canonical(&snapshot).unwrap()).unwrap()
}

#[test]
fn c6_restored_grant_uses_its_own_native_pulse_clock() {
    use iroha_data_model::governance::economics::frame;

    let mut mandate = sample_mandate();
    let mut policy = campaign(&mandate);
    mandate.civic_policy = Some(frame(&policy).unwrap());
    let grant = EconomicActionV1::Grant;
    // A different ballot cadence in another phase cannot change the
    // original cutoff measured in blocks. Only the native pulse period matters.
    let first = restored_policy(1_000, 20);
    let later = restored_policy(500, 20);
    assert_ne!(first.binding, later.binding);
    check_frozen_campaign(&mandate, grant, &first).unwrap();
    check_frozen_campaign(&mandate, grant, &later).unwrap();
    let other = restored_policy(1_000, 30);
    assert!(matches!(
        check_frozen_campaign(&mandate, grant, &other),
        Err(ExecutionAttemptError::Rejected(e)) if e == invalid("InvalidTerms")
    ));
    // A successor never reschedules an earlier grant's campaign.
    check_frozen_campaign(&mandate, EconomicActionV1::Terminate, &other).unwrap();
    policy.experiment.as_mut().unwrap().slot = 39;
    mandate.civic_policy = Some(frame(&policy).unwrap());
    assert!(matches!(
        check_frozen_campaign(&mandate, grant, &first),
        Err(ExecutionAttemptError::Rejected(e)) if e == invalid("InvalidTerms")
    ));
}

#[test]
fn c6_grant_requires_the_first_native_pulse_after_campaign_cutoff() {
    use crate::{
        governance::{
            economic_participation::CivicStateV1, parliament::seed_npos_sortition_cadence_for_tests,
        },
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::{block::BlockHeader, governance::economics::frame};

    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(10).unwrap(),
        None,
        None,
        1_000,
        0,
    ));
    let mut tx = block.transaction();
    seed_npos_sortition_cadence_for_tests(&mut tx, 20);
    let original = restored_policy(
        1_000,
        crate::smartcontracts::isi::world::isi::parliament_sortition_pulse_epoch_length_v1(&mut tx)
            .unwrap(),
    );
    let mut mandate = sample_mandate();
    mandate.root = *tx.network_id().as_bytes();
    let mut policy = campaign(&mandate);
    // Slot 18 is off cadence. Slot 39 is native but skips the first eligible pulse.
    for slot in [19, 18, 39] {
        policy.experiment.as_mut().unwrap().slot = slot;
        mandate.civic_policy = Some(frame(&policy).unwrap());
        mandate.validate().unwrap();
        let grant = EconomicActionV1::Grant;
        grant.check_enrollment(&mandate, tx.block_height()).unwrap();
        let mut civic = CivicStateV1::new(policy.clone()).unwrap();
        let runtime = civic.sync_pulse(&tx).map(|_| ());
        // Admission and G3 share this live World check. They must never accept
        // a campaign whose very first enrollment would already be refused.
        let result = live_terms(&tx, &mandate, grant);
        if slot == 19 {
            assert_eq!(runtime, Ok(()));
            result.unwrap();
        } else {
            assert_eq!(runtime, Err(RefusalV1::InvalidTerms));
            assert!(
                matches!(
                    result,
                    Err(ExecutionAttemptError::Rejected(e)) if e == invalid("InvalidTerms")
                ),
                "campaign slot {slot} must be refused"
            );
        }
    }
    // An already installed campaign keeps its slot even if the active
    // schedule has since changed. It must still be possible to wind it down.
    policy.experiment.as_mut().unwrap().slot = 19;
    mandate.civic_policy = Some(frame(&policy).unwrap());
    crate::governance::parliament::seed_consensus_schedule_for_tests(
        &mut tx,
        iroha_data_model::parameter::system::SumeragiConsensusMode::Permissioned,
        20,
    );
    assert!(matches!(
        live_terms(&tx, &mandate, EconomicActionV1::Grant),
        Err(ExecutionAttemptError::Rejected(e)) if e == invalid("InvalidTerms")
    ));
    check_frozen_campaign(&mandate, EconomicActionV1::Grant, &original).unwrap();
    for action in [EconomicActionV1::Suspend, EconomicActionV1::Terminate] {
        live_terms(&tx, &mandate, action).unwrap();
    }
    policy.experiment = None;
    mandate.civic_policy = Some(frame(&policy).unwrap());
    live_terms(&tx, &mandate, EconomicActionV1::Grant).unwrap();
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
