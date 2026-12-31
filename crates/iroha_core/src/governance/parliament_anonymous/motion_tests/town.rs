//! A network of citizens on which a test runs whole economic motions.
//!
//! Acceptances, openings and draw requests go through the instructions that a node executes.
//! The deterministic reducer driver plays the block-start pass, the invited people and the
//! ballots, and the economic authority applies the effect. A restart builds a new State from
//! the encoded rows and repeats the restore checks.

use std::collections::BTreeSet;

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    Registrable,
    account::{Account, AccountId},
    asset::{Asset, AssetBalancePolicy, AssetDefinition},
    block::{BlockHeader, consensus::SumeragiRootScope},
    domain::Domain,
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1, ParliamentCandidateTestingPolicyV1,
            RuntimeEnactmentReceiptV1, SubmitAnonymousParliamentTransitionV1,
            checked_anonymous_execution_failure_root_v1,
            checked_anonymous_governance_attempt_id_v1,
            checked_anonymous_governance_certificate_id_v1,
        },
        economics::{
            ActionV1, MandateV1, OperationV1,
            authority::{
                ECONOMIC_REVIEW_BODIES_V1, EconomicActionV1, EconomicMotionV1, EconomicProposalV1,
                EconomicStageV1,
            },
            frame, sample_mandate,
        },
        types::{
            GovernanceAttemptId, GovernanceAttemptStatusV1, ParliamentBody, ProposalContentId,
            ProposalKind,
        },
    },
    isi::{
        Register, Unregister, error::InstructionExecutionError,
        producer_finance::ExecuteEconomicOperationV1,
    },
    nexus::AxtAssetIncarnationV1,
    parameter::{Parameter, ParliamentBallotParametersV1, system::SumeragiConsensusMode},
};
use iroha_model_base::{chain::ChainId, domain::DomainId};
use iroha_primitives::numeric::{NumericSpec, Quantity};
use mv::storage::StorageReadOnly;

use super::super::{
    AnonymousBallotDecisionV1, AnonymousExecutionOutcomeV1, AnonymousLifecycleItemV1,
    AnonymousParliamentAttemptStateV1 as Attempt,
    test_driver::{CADENCE_BLOCKS, CREATED_HEIGHT, CREATED_MS, Driver, anchor, citizens, network},
};
use crate::{
    execution_attempt::ExecutionAttemptError,
    governance::{
        economic_authority::{
            self,
            tests::{StandIn, example},
        },
        parliament::{seed_consensus_schedule_for_tests, seed_npos_policy_for_tests},
    },
    runtime::{
        activate_additions_for_testing,
        catalog::additions::{PARLIAMENT_ANONYMOUS, PARLIAMENT_ECONOMICS},
    },
    smartcontracts::{Execute, isi::producer_finance},
    state::{
        CitizenshipRecord, State, StateTransaction, World, WorldReadOnly,
        parliament_anonymous_tables::{
            derived_due_index, eligible_citizens, seed_due_index, store_attempt, validate_cut,
        },
    },
    sumeragi::lanes::routing::test_support::metadata,
};

pub(super) const DAY_MS: u64 = 86_400_000;
const JURY: ParliamentBody = ParliamentBody::PolicyJury;

/// Someone who is not one of the numbered citizens.
pub(super) fn person(tag: u8) -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![tag; 32], Algorithm::Ed25519)
            .expect("a test key")
            .public_key()
            .clone(),
    )
}

/// The citizens, their State and its clock.
pub(super) struct Town {
    pub(super) state: State,
    pub(super) height: u64,
    pub(super) now_ms: u64,
    /// The proposer of [`Self::grant`], a citizen without an office.
    pub(super) proposer: AccountId,
    slots: u16,
    _ballots: StandIn,
}

/// The network without any citizen or motion.
fn base(
    accounts: impl IntoIterator<Item = AccountId>,
    balances: impl IntoIterator<Item = Asset>,
    slots: u16,
) -> World {
    let issuer = person(0xf0);
    let domain = DomainId::try_new("island", "universal").expect("a domain");
    let asset = sample_mandate().currency.asset;
    let shell = AssetDefinition::new(
        asset.clone(),
        "Shell",
        NumericSpec::fractional(0),
        AssetBalancePolicy::Global,
        Some(domain.clone()),
    )
    .build(&issuer);
    let accounts: BTreeSet<_> = accounts.into_iter().chain([issuer.clone()]).collect();
    let mut world = World::with_assets(
        [Domain::new(domain).build(&issuer)],
        accounts
            .into_iter()
            .map(|account| Account::new(account.clone()).build(&account)),
        [shell],
        balances,
        [],
    );
    // This fixture starts after genesis. Restore the same registration on every restart.
    world.axt_asset_incarnations.insert(
        asset,
        AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"economic-motion-tests/Shell").as_ref())
            .expect("the Shell asset incarnation"),
    );
    let ballot = ParliamentBallotParametersV1 {
        max_nonterminal_attempts: slots,
        ..ParliamentBallotParametersV1::default()
    };
    let mut block = world.block();
    for parameter in [
        metadata(SumeragiRootScope::Global),
        Parameter::Custom(
            crate::smartcontracts::isi::domain::monetary_test_support::fees()
                .into_custom_parameter()
                .expect("the fee policy"),
        ),
        // Account deletion reads the committed staking policy even with no stakers.
        crate::sumeragi::test_chain::authored_staking_fixture_parameter(),
        // The same nominee can register again under the original test key.
        crate::sumeragi::test_chain::crypto_fixture_policy()
            .into_parameter()
            .expect("the town's ordinary signature policy"),
        Parameter::Custom(
            ParliamentCandidateTestingPolicyV1::CANDIDATE_V1
                .to_custom_parameter()
                .expect("candidate policy"),
        ),
        Parameter::Custom(ballot.to_custom_parameter().expect("ballot parameters")),
    ] {
        block
            .set_parameter_for_testing(parameter)
            .expect("a committed parameter");
    }
    block.commit();
    activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).expect("Parliament");
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).expect("economics");
    world
}

fn chain() -> ChainId {
    ChainId::from("economic-motion-tests")
}

fn on(world: World) -> State {
    State::new_with_chain_and_network_id_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        chain(),
        network(),
    )
}

fn header(height: u64, now_ms: u64) -> BlockHeader {
    BlockHeader::new(height.try_into().expect("a height"), None, None, now_ms, 0)
}

fn reencoded<T>(row: &T) -> T
where
    T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>,
{
    norito::decode_canonical(&norito::encode_canonical(row).expect("encode")).expect("decode")
}

/// Everyone invited to `body` takes the seat, except `absent`.
fn take_seats(driver: &mut Driver, body: ParliamentBody, absent: &BTreeSet<AccountId>) {
    let id = driver.id();
    let (generation, election) = driver.state.active_election(body).expect("an election");
    let election = &driver.state.generations()[generation].elections()[election];
    let election_id = election.id();
    let invited: Vec<_> = election
        .primaries()
        .iter()
        .chain(election.alternates())
        .map(|seat| seat.member.clone())
        .filter(|member| !absent.contains(member))
        .collect();
    let jury = matches!(body, JURY | ParliamentBody::ConfirmationJury);
    for member in invited {
        if jury {
            driver
                .state
                .accept_binding_seat(id, election_id, body, &member, driver.now_ms)
        } else {
            driver.state.record_invitation_response(
                id,
                election_id,
                body,
                &member,
                true,
                driver.now_ms,
            )
        }
        .expect("take the seat");
    }
}

/// Everyone invited to the Policy Jury, the alternates last.
fn invited(attempt: &Attempt) -> Vec<AccountId> {
    let (generation, election) = attempt.active_election(JURY).expect("the jury's election");
    let election = &attempt.generations()[generation].elections()[election];
    election
        .primaries()
        .iter()
        .chain(election.alternates())
        .map(|seat| seat.member.clone())
        .collect()
}

/// Everyone who ever sat in a body of `attempt`.
pub(super) fn seated(attempt: &Attempt) -> BTreeSet<AccountId> {
    attempt
        .policy()
        .required_bodies
        .iter()
        .filter_map(|entry| attempt.body(entry.body))
        .flat_map(|body| body.seats().iter().map(|seat| seat.member.clone()))
        .collect()
}

/// `motion` at one of its votes.
pub(super) fn at(motion: &EconomicMotionV1, stage: EconomicStageV1) -> EconomicProposalV1 {
    EconomicProposalV1 {
        motion: motion.clone(),
        stage,
    }
}

impl Town {
    /// `voters` citizens, five officers and a proposer, all registered long ago.
    pub(super) fn new(voters: u32) -> Self {
        Self::with_slots(
            voters,
            ParliamentBallotParametersV1::default().max_nonterminal_attempts,
        )
    }

    /// [`Self::new`] with room for `slots` open attempts.
    pub(super) fn with_slots(voters: u32, slots: u16) -> Self {
        let proposer = person(0xf1);
        let registered: BTreeSet<_> = citizens(voters)
            .into_iter()
            .chain(sample_mandate().roles().into_iter().cloned())
            .chain([proposer.clone()])
            .collect();
        let world = base(registered.iter().cloned(), [], slots);
        let mut block = world.block();
        for account in registered {
            let bond = CitizenshipRecord::new(account.clone(), Quantity::from(150_u32), 1);
            block.citizens.insert(account, bond);
        }
        block.commit();
        Self {
            state: on(world),
            height: CREATED_HEIGHT,
            now_ms: CREATED_MS,
            proposer,
            slots,
            _ballots: StandIn::new(),
        }
    }

    /// Run `step` in the next block. A refused step changes nothing.
    pub(super) fn transact<R>(
        &mut self,
        step: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<R, InstructionExecutionError>,
    ) -> Result<R, String> {
        self.height += 1;
        self.now_ms += 1_000;
        let mut block = self.state.block(header(self.height, self.now_ms));
        let mut tx = block.transaction();
        let result = step(&mut tx);
        assert!(!tx.is_execution_deferred(), "a node could not decide");
        if result.is_ok() {
            tx.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("publish the block");
        }
        result.map_err(|error| error.to_string())
    }

    /// Let `ms` pass without a block.
    pub(super) fn wait(&mut self, ms: u64) {
        self.now_ms += ms;
    }

    pub(super) fn join(&mut self, account: &AccountId) {
        let height = self.height + 1;
        self.transact(|tx| {
            let bond = CitizenshipRecord::new(account.clone(), Quantity::from(150_u32), height);
            tx.world.citizens.insert(account.clone(), bond);
            Ok(())
        })
        .expect("register");
    }

    /// Withdraw the bond of `account`, if no open attempt holds it.
    pub(super) fn leave(&mut self, account: &AccountId) -> Result<(), String> {
        self.transact(|tx| {
            if crate::state::parliament_anonymous_tables::retains_citizenship_bond(
                &tx.world, account,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    "an open attempt holds this bond".into(),
                ));
            }
            tx.world.citizens.remove(account.clone());
            Ok(())
        })
    }

    /// `account` deletes itself.
    pub(super) fn delete(&mut self, account: &AccountId) -> Result<(), String> {
        self.transact(|tx| Unregister::account(account.clone()).execute(account, tx))
    }

    /// `account` registers again.
    pub(super) fn create(&mut self, account: &AccountId) -> Result<(), String> {
        self.transact(|tx| Register::account(Account::new(account.clone())).execute(account, tx))
    }

    pub(super) fn attempt(&self, id: GovernanceAttemptId) -> Attempt {
        self.state
            .view()
            .world()
            .parliament_anonymous_attempts()
            .get(&id)
            .expect("a stored attempt")
            .clone()
    }

    /// The mandate that a first grant installs on this network.
    pub(super) fn terms(&self) -> MandateV1 {
        MandateV1 {
            root: *network().as_bytes(),
            expires: 10_000_000,
            review: 9_000_000,
            ..sample_mandate()
        }
    }

    /// A motion of `proposer` for `action` on `terms`, which replace `prior`.
    pub(super) fn motion(
        proposer: &AccountId,
        action: EconomicActionV1,
        terms: &MandateV1,
        prior: Option<&MandateV1>,
    ) -> EconomicMotionV1 {
        EconomicMotionV1 {
            proposer: proposer.clone(),
            root: terms.root,
            facility: terms.facility,
            action,
            mandate: norito::encode_canonical(terms).expect("encode the mandate"),
            recusals: EconomicProposalV1::required_recusals(proposer, terms, prior)
                .expect("the exclusions"),
            ..example().motion
        }
    }

    /// The proposer's motion for the first grant.
    pub(super) fn grant(&self) -> EconomicMotionV1 {
        Self::motion(&self.proposer, EconomicActionV1::Grant, &self.terms(), None)
    }

    /// The proposer's motion to end the granted power.
    pub(super) fn termination(&self) -> EconomicMotionV1 {
        let granted = self.terms();
        let end = MandateV1 {
            sequence: 2,
            predecessor: Some(granted.id().expect("the mandate")),
            ..granted.clone()
        };
        Self::motion(
            &self.proposer,
            EconomicActionV1::Terminate,
            &end,
            Some(&granted),
        )
    }

    /// `signer` accepts the office that `motion` gives them.
    pub(super) fn accept(
        &mut self,
        motion: &EconomicMotionV1,
        signer: &AccountId,
    ) -> Result<(), String> {
        let terms: MandateV1 = norito::decode_canonical(&motion.mandate).expect("the mandate");
        let request = ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: terms.facility,
            business: terms.facility,
            mandate: terms.id().expect("the mandate"),
            operation: motion.digest().expect("the motion"),
            prior: 0,
            action: ActionV1::AcceptOffice {
                motion: frame(motion).expect("frame the motion"),
            },
        })
        .expect("a request");
        self.transact(|tx| request.execute(signer, tx))
    }

    /// Every officer of the first grant signs for `motion`.
    pub(super) fn officers_accept(&mut self, motion: &EconomicMotionV1) {
        for officer in sample_mandate().roles() {
            self.accept(motion, officer).expect("accept the office");
        }
    }

    /// The proposer opens attempt `sequence` of `proposal`.
    pub(super) fn open(
        &mut self,
        proposal: &EconomicProposalV1,
        sequence: u32,
    ) -> Result<GovernanceAttemptId, String> {
        let terms: MandateV1 =
            norito::decode_canonical(&proposal.motion.mandate).expect("the mandate");
        let content = ProposalContentId::derive_checked_v1(&ProposalKind::EconomicMandate(
            Box::new(proposal.clone()),
        ))
        .expect("the content");
        let id = checked_anonymous_governance_attempt_id_v1(content, sequence).expect("an attempt");
        let request = ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: terms.facility,
            business: terms.facility,
            mandate: terms.id().expect("the mandate"),
            operation: id.into_bytes(),
            prior: terms.sequence - 1,
            action: ActionV1::CreateEconomicAttempt {
                proposal: frame(proposal).expect("frame the proposal"),
                attempt_sequence: sequence,
            },
        })
        .expect("a request");
        self.transact(|tx| {
            // The epoch of the schedule reaches past this block, and its end is a pulse.
            let end = (tx.block_height() + 2).next_multiple_of(CADENCE_BLOCKS);
            seed_npos_policy_for_tests(tx, CADENCE_BLOCKS);
            seed_consensus_schedule_for_tests(tx, SumeragiConsensusMode::Npos, end);
            request.execute(&proposal.motion.proposer, tx)
        })?;
        Ok(id)
    }

    /// Anyone asks for the first draw of `id`.
    pub(super) fn request(&mut self, id: GovernanceAttemptId) -> Result<(), String> {
        self.submit(
            id,
            AnonymousParliamentTransitionV1::RegisterInitialSortition,
        )
    }

    /// Anyone asks for another draw of `id`.
    pub(super) fn request_again(&mut self, id: GovernanceAttemptId) -> Result<(), String> {
        self.submit(id, AnonymousParliamentTransitionV1::RegisterSortitionRetry)
    }

    fn submit(
        &mut self,
        id: GovernanceAttemptId,
        transition: AnonymousParliamentTransitionV1,
    ) -> Result<(), String> {
        let request = SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id: id,
            transition,
        };
        self.transact(|tx| request.execute(&person(0xf2), tx))
    }

    /// Whether the first draw of `id` may be requested in the next block. It changes nothing.
    pub(super) fn may_request(&mut self, id: GovernanceAttemptId) -> bool {
        let request = SubmitAnonymousParliamentTransitionV1 {
            governance_attempt_id: id,
            transition: AnonymousParliamentTransitionV1::RegisterInitialSortition,
        };
        let mut accepted = false;
        let undone = self.transact(|tx| {
            accepted = request.execute(&person(0xf2), tx).is_ok();
            Err::<(), _>(InstructionExecutionError::InvariantViolation(
                "only a question".into(),
            ))
        });
        assert!(undone.is_err());
        accepted
    }

    /// What a restart says about `change` to the attempt `id`, which no transaction can
    /// make. The attempt is put back.
    pub(super) fn restart_with(
        &mut self,
        id: GovernanceAttemptId,
        change: impl FnOnce(&mut Attempt),
    ) -> Result<(), String> {
        let kept = self.attempt(id);
        let mut changed = kept.clone();
        change(&mut changed);
        assert_ne!(changed, kept);
        self.overwrite(id, changed);
        let result = self.restore();
        self.overwrite(id, kept);
        assert_eq!(self.restore(), Ok(()));
        result
    }

    pub(super) fn overwrite(&mut self, id: GovernanceAttemptId, attempt: Attempt) {
        self.transact(|tx| {
            tx.world.parliament_anonymous_attempts.insert(id, attempt);
            Ok(())
        })
        .expect("replace the attempt");
    }

    /// Drop the attempt `id` and its entry in the due index, as if it had never opened.
    pub(super) fn forget(&mut self, id: GovernanceAttemptId) -> Attempt {
        let attempt = self.attempt(id);
        self.transact(|tx| {
            tx.world.parliament_anonymous_attempts.remove(id);
            tx.world.parliament_anonymous_due.remove(id);
            Ok(())
        })
        .expect("forget the attempt");
        attempt
    }

    /// Put a forgotten open attempt back.
    pub(super) fn recall(&mut self, attempt: Attempt) {
        self.transact(|tx| {
            store_attempt(&mut tx.world, attempt.attempt().id, attempt);
            Ok(())
        })
        .expect("put the attempt back");
    }

    fn driver(&self, id: GovernanceAttemptId) -> Driver {
        Driver {
            state: self.attempt(id),
            height: self.height,
            now_ms: self.now_ms,
            citizens: Vec::new(),
        }
    }

    /// Keep what `driver` did to its attempt.
    fn keep(&mut self, driver: Driver) {
        self.height = driver.height;
        self.now_ms = driver.now_ms;
        self.transact(|tx| {
            store_attempt(&mut tx.world, driver.id(), driver.state);
            Ok(())
        })
        .expect("store the attempt");
    }

    /// Drive the attempt `id` with the reducer's own block-start items.
    pub(super) fn drive<R>(
        &mut self,
        id: GovernanceAttemptId,
        run: impl FnOnce(&mut Driver) -> R,
    ) -> R {
        let mut driver = self.driver(id);
        let result = run(&mut driver);
        self.keep(driver);
        result
    }

    /// Run the requested draw. The first `absent` people invited to the Policy Jury ignore
    /// every invitation, and everyone else accepts.
    pub(super) fn seat(&mut self, id: GovernanceAttemptId, absent: usize) {
        self.seat_without(id, |jury| {
            let absent: BTreeSet<_> = jury.into_iter().take(absent).collect();
            (absent.clone(), absent)
        });
    }

    /// Run the requested draw. Only `count` people take a seat in the Policy Jury, and
    /// everyone accepts every other seat.
    pub(super) fn seat_only(&mut self, id: GovernanceAttemptId, count: usize) {
        self.seat_without(id, |jury| {
            (BTreeSet::new(), jury.into_iter().skip(count).collect())
        });
    }

    /// `absent` picks from the people invited to the Policy Jury who ignores the public
    /// bodies and who ignores the jury.
    fn seat_without(
        &mut self,
        id: GovernanceAttemptId,
        absent: impl FnOnce(Vec<AccountId>) -> (BTreeSet<AccountId>, BTreeSet<AccountId>),
    ) {
        self.drive(id, |driver| {
            driver.advance_to_slot();
            let (public, jury) = absent(invited(&driver.state));
            for body in ECONOMIC_REVIEW_BODIES_V1 {
                take_seats(driver, body, &public);
            }
            take_seats(driver, JURY, &jury);
            let closed = driver.step();
            assert_eq!(closed.len(), 9, "{closed:?}");
            assert!(
                closed
                    .iter()
                    .all(|item| matches!(item, AnonymousLifecycleItemV1::CloseInvitations { .. })),
                "{closed:?}"
            );
        });
    }

    /// Run another draw of the Policy Jury alone. Everyone it invites accepts.
    pub(super) fn seat_again(&mut self, id: GovernanceAttemptId) {
        self.drive(id, |driver| {
            driver.advance_to_slot();
            take_seats(driver, JURY, &BTreeSet::new());
            driver.step();
        });
    }

    /// Nobody accepts a seat, and the block that ends the invitations has no room left after
    /// the Policy Jury. The next block closes the other bodies.
    pub(super) fn close_the_jury_alone(&mut self, id: GovernanceAttemptId) {
        self.drive(id, |driver| {
            driver.advance_to_slot();
            let due_ms = driver.state.lifecycle_items().expect("items")[0].due_ms;
            driver.height += 1;
            driver.now_ms = due_ms;
            let due = driver.state.due_lifecycle_items(due_ms).expect("items");
            let jury = due.iter().find(|due| due.item.body() == Some(JURY));
            let jury = jury.expect("the invitations of the jury").item;
            let at = driver.at(0);
            driver
                .state
                .apply_lifecycle_item(jury, at, |_| unreachable!("nobody took a seat"))
                .expect("close the jury");
        });
    }

    /// Every public body reaches its finding.
    pub(super) fn conclude(&mut self, id: GovernanceAttemptId) {
        self.drive(id, |driver| {
            for body in ECONOMIC_REVIEW_BODIES_V1 {
                driver.conclude_public(body);
            }
        });
    }

    /// Every public body reaches its finding and the Policy Jury ends its deliberation.
    pub(super) fn deliberate(&mut self, id: GovernanceAttemptId) {
        self.conclude(id);
        self.drive(id, |driver| driver.deliberate(JURY));
    }

    /// Review, draw and deliberation of the opened attempt `id`, up to its vote.
    pub(super) fn prepare(&mut self, id: GovernanceAttemptId, absent: usize) {
        self.drive(id, Driver::qualify);
        self.request(id).expect("the first draw");
        self.seat(id, absent);
        self.deliberate(id);
    }

    /// Seats of the jury `body` that took part in the draw of `id`.
    pub(super) fn seats(&self, id: GovernanceAttemptId, body: ParliamentBody) -> u32 {
        u32::from(
            self.attempt(id)
                .sealed_body(body)
                .expect("a sealed jury")
                .seats,
        )
    }

    /// Count the ballots `(aye, nay, abstain)` of `body`. A narrow result asks the real
    /// authority who may still join a Confirmation Jury.
    pub(super) fn count(
        &mut self,
        id: GovernanceAttemptId,
        body: ParliamentBody,
        ballots: (u32, u32, u32),
    ) -> AnonymousBallotDecisionV1 {
        let mut driver = self.driver(id);
        let record = driver.close_record(body, ballots);
        let decision = {
            let view = self.state.view();
            let bond = &driver
                .state
                .policy()
                .sortition_policy
                .minimum_citizenship_bond;
            let eligible = eligible_citizens(view.world().citizens(), bond);
            let voters = economic_authority::confirmation_voters(view.world(), &id, eligible)
                .expect("a stored attempt");
            driver
                .state
                .close_ballot(id, record, &network(), || voters)
                .expect("a valid closure")
        };
        self.keep(driver);
        decision
    }

    /// Seat the Confirmation Jury of `id` and end its deliberation.
    pub(super) fn confirm(&mut self, id: GovernanceAttemptId) {
        let body = ParliamentBody::ConfirmationJury;
        self.drive(id, |driver| {
            driver.advance_to_slot();
            take_seats(driver, body, &BTreeSet::new());
            driver.step();
            driver.deliberate(body);
        });
    }

    /// Apply the certified effect of `id` when it is due, as the block-start pass does.
    pub(super) fn enact(&mut self, id: GovernanceAttemptId) -> Result<(), String> {
        let mut attempt = self.attempt(id);
        let certificate = attempt.certificate().expect("a certificate");
        let due = certificate.enact_at_ms().expect("a due time");
        let certificate_id =
            checked_anonymous_governance_certificate_id_v1(certificate).expect("a certificate id");
        self.height += 1;
        self.now_ms = (self.now_ms + 1_000).max(due);
        let anchor = anchor(self.height, 0, self.now_ms);
        let failure = checked_anonymous_execution_failure_root_v1(certificate, anchor)
            .expect("a failure root");
        let mut block = self.state.block(header(self.height, self.now_ms));
        let mut tx = block.transaction();
        let head = crate::smartcontracts::isi::world::isi::parliament_expected_head_v1(
            attempt.proposal(),
            &tx,
        );
        let head = match head {
            Ok(head) => head,
            Err(error) => panic!("the head of the power: {error:?}"),
        };
        let (status, outcome, result) = if head != attempt.expected_head() {
            (
                GovernanceAttemptStatusV1::Superseded,
                AnonymousExecutionOutcomeV1::Superseded(head),
                Err("superseded".to_owned()),
            )
        } else {
            match economic_authority::enact(
                &mut tx,
                &attempt,
                *certificate_id.as_bytes(),
                self.height,
            ) {
                Ok(()) => (
                    GovernanceAttemptStatusV1::Enacted,
                    AnonymousExecutionOutcomeV1::Enacted,
                    Ok(()),
                ),
                Err(ExecutionAttemptError::Rejected(error)) => {
                    drop(tx);
                    tx = block.transaction();
                    (
                        GovernanceAttemptStatusV1::ExecutionFailed,
                        AnonymousExecutionOutcomeV1::ExecutionFailed(failure),
                        Err(error.to_string()),
                    )
                }
                Err(ExecutionAttemptError::Deferred(_)) => panic!("a node could not decide"),
            }
        };
        attempt.settle_for_test(status, anchor, outcome);
        let receipt = RuntimeEnactmentReceiptV1 {
            anchor,
            governance_attempt_id: id,
            status,
            stage: attempt.attempt().stage,
            attempt_state_digest:
                iroha_data_model::governance::anonymous_ballot::digests::attempt_state_digest_v1(
                    &attempt,
                )
                .expect("a State digest"),
        };
        tx.world
            .parliament_anonymous_runtime_enactments
            .insert(id, receipt);
        store_attempt(&mut tx.world, id, attempt);
        tx.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("publish the block");
        result
    }

    /// One whole stage: everyone except `absent` people takes part, and `abstaining` seated
    /// people cast no ballot. Everybody else votes yes.
    pub(super) fn carry(
        &mut self,
        proposal: &EconomicProposalV1,
        absent: usize,
        abstaining: u32,
    ) -> GovernanceAttemptId {
        let id = self.open(proposal, 0).expect("open the stage");
        self.prepare(id, absent);
        let yes = self.seats(id, JURY) - abstaining;
        assert_eq!(
            self.count(id, JURY, (yes, 0, 0)),
            AnonymousBallotDecisionV1::Certified
        );
        self.enact(id).expect("the approved stage takes effect");
        id
    }

    /// Carry `motion` through its two assemblies.
    pub(super) fn carry_assemblies(&mut self, motion: &EconomicMotionV1) -> GovernanceAttemptId {
        let first = self.carry(&at(motion, EconomicStageV1::FirstAssembly), 0, 0);
        self.carry(&at(motion, EconomicStageV1::SecondAssembly(first)), 0, 0)
    }

    /// Stop the node, and start it again from its encoded rows.
    pub(super) fn restart(&mut self) {
        let state = {
            let view = self.state.view();
            let from = view.world();
            // The blank State is at height zero. Load the synthetic cut after
            // construction and check it against the driver's own height below.
            let state = on(base(
                from.accounts().iter().map(|(id, _)| id.clone()),
                from.assets()
                    .iter()
                    .map(|(id, value)| Asset::new(id.clone(), value.as_ref().clone())),
                self.slots,
            ));
            let mut block = state.world.block();
            // Rebuild the asset indexes and supply from the balances above.
            // Receiving restrictions and their revisions live on the account.
            for (account, value) in from.accounts().iter() {
                block.accounts.insert(account.clone(), value.clone());
            }
            for (account, record) in from.citizens().iter() {
                block.citizens.insert(account.clone(), record.clone());
            }
            for (id, attempt) in from.parliament_anonymous_attempts().iter() {
                block
                    .parliament_anonymous_attempts
                    .insert(*id, reencoded(attempt));
            }
            for (id, receipt) in from.parliament_anonymous_runtime_enactments().iter() {
                block
                    .parliament_anonymous_runtime_enactments
                    .insert(*id, reencoded(receipt));
            }
            for (name, row) in from.economic_records().iter() {
                block.economic_records.insert(name.clone(), row.clone());
            }
            seed_due_index(&mut block);
            block.commit();
            state
        };
        self.state = state;
        assert_eq!(self.restore(), Ok(()));
    }

    /// The checks of a restored cut. A candidate ballot has neither registrations nor an
    /// effect, so the parts that need them check the attempt just before its effect.
    pub(super) fn restore(&self) -> Result<(), String> {
        let view = self.state.view();
        let world = view.world();
        let attempts = world.parliament_anonymous_attempts();
        assert!(
            world
                .parliament_anonymous_due()
                .iter()
                .map(|(id, scopes)| (*id, scopes.clone()))
                .eq(derived_due_index(world)),
            "the due index is the one of the open attempts"
        );
        let mut complete = true;
        for (id, attempt) in attempts.iter() {
            let failed = |error: &dyn core::fmt::Display| format!("{id:?}: {error}");
            attempt
                .validate_restored_height_v1(self.height)
                .map_err(|error| failed(&error))?;
            attempt
                .unsettled_for_test()
                .validate(&network())
                .map_err(|error| failed(&error))?;
            attempt
                .validate_restored_retry_v1(|earlier| attempts.get(earlier))
                .map_err(|error| failed(&error))?;
            let proposal = attempt.economic_proposal().expect("an economic attempt");
            economic_authority::validate_retained(world, &network(), attempt, proposal).map_err(
                |error| match error {
                    ExecutionAttemptError::Rejected(error) => failed(&error),
                    ExecutionAttemptError::Deferred(_) => panic!("a node could not decide"),
                },
            )?;
            complete &= attempt.execution().is_none()
                && attempt
                    .generations()
                    .iter()
                    .flat_map(|generation| generation.elections())
                    .all(|election| {
                        attempt
                            .accepted_assignments(election.id())
                            .is_ok_and(BTreeSet::is_empty)
                    });
        }
        if complete {
            validate_cut(world, &chain(), &network(), self.height)
                .map_err(|error| format!("{error:?}"))?;
        }
        producer_finance::validate_restore(world, &network(), self.height, Some(self.now_ms))
    }
}
