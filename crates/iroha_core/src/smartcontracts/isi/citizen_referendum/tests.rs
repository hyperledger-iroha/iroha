//! Creation, ballots and closing of citizen referenda, on a ledger with real block starts.

use core::num::NonZeroU64;
use std::collections::BTreeSet;

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::{Account, AccountController},
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::{BlockHeader, consensus::SumeragiRootScope},
    isi::{
        ReplaceAccountController,
        governance::{RegisterCitizen, UnregisterCitizen},
    },
    nexus::AxtAssetIncarnationV1,
    parameter::{BlockParameter, FastpqSourcePolicyV1, Parameter},
    permission::Permission,
    prelude::{Domain, Registrable as _, Unregister},
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::NumericSpec;

use super::*;
use crate::{
    governance::account_reads::{CitizenshipBondBlockerV1, citizenship_bond_blockers},
    kura::Kura,
    query::store::LiveQueryStore,
    runtime::{activate_additions_for_testing, catalog::additions::CITIZEN_REFERENDA},
    smartcontracts::isi::domain::monetary_test_support,
    state::{State, World, parameter_cell_block_for_testing, set_parameter_cell_for_testing},
    sumeragi::{lanes::routing, test_chain::crypto_fixture_policy},
};

/// Notice between a creation and its first voting height.
const NOTICE: u64 = 2;
/// Longest voting window.
const SPAN: u64 = 8;
const BOND: u64 = 50;
const BALANCE: u64 = 1_000;
/// The refusal of a ballot for which the ledger has no room.
const CAPACITY: &str = "global retained governance lock count exceeds mandatory source allowance";

fn controller(seed: u8) -> AccountController {
    let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key");
    AccountController::single(key.public_key().clone())
}

fn account(seed: u8) -> AccountId {
    controller(seed).account_id().expect("fixture account")
}

fn whole(error: &Error) -> String {
    let first: &dyn std::error::Error = error;
    std::iter::successors(Some(first), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// A ledger with two future citizens, one outsider and one asset for bonds and votes.
struct Ledger {
    state: State,
    height: u64,
    ann: AccountId,
    ben: AccountId,
    outsider: AccountId,
    escrow: AccountId,
    asset: AssetDefinitionId,
}

impl Ledger {
    /// A ledger that does not select the addition.
    fn unselected() -> Self {
        Self::founded(None)
    }

    /// The same ledger. `ballots` limits how many public ballots it retains at once, which a
    /// network fixes at genesis.
    fn founded(ballots: Option<u32>) -> Self {
        let [ann, ben, outsider, escrow, slashed] = [1, 2, 3, 4, 5].map(account);
        let domain = DomainId::try_new("civic", "universal").expect("domain ID");
        let asset = AssetDefinitionId::derive_from_components(
            domain.clone(),
            "vote".parse().expect("asset name"),
        );
        let mut world = World::with_assets(
            [Domain::new(domain.clone()).build(&ann)],
            [&ann, &ben, &outsider, &escrow, &slashed].map(|id| Account::new(id.clone()).build(id)),
            [AssetDefinition::new(
                asset.clone(),
                "Vote",
                NumericSpec::fractional(2),
                AssetBalancePolicy::Global,
                Some(domain),
            )
            .build(&ann)],
            [&ann, &ben, &outsider].map(|id| {
                Asset::new(
                    AssetId::new(asset.clone(), id.clone()),
                    Quantity::from(BALANCE),
                )
            }),
            [],
        );
        monetary_test_support::install(&mut world);
        world
            .set_parameter_for_testing(
                crypto_fixture_policy()
                    .into_parameter()
                    .expect("crypto policy"),
            )
            .expect("crypto policy");
        world.axt_asset_incarnations.insert(
            asset.clone(),
            AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"vote").as_ref())
                .expect("asset incarnation"),
        );
        // Boxed instructions run only where a genesis block has fixed the network's root.
        let mut parameters = parameter_cell_block_for_testing(&world).expect("parameter block");
        set_parameter_cell_for_testing(
            &mut parameters,
            routing::test_support::metadata(SumeragiRootScope::Global),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("global root scope");
        if let Some(ballots) = ballots {
            let block = parameters.get().block();
            let source = block.fastpq_source();
            let mut mandatory = source.mandatory;
            mandatory.max_retained_obligations = ballots;
            let policy = FastpqSourcePolicyV1::from_sizing(
                block.execution_output(),
                source.intrinsic,
                mandatory,
                FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS,
            )
            .expect("source policy");
            set_parameter_cell_for_testing(
                &mut parameters,
                Parameter::Block(BlockParameter::FastpqSource(policy)),
                world.sccp_committee_generations.allocation_budget(),
            )
            .expect("source policy");
        }
        parameters.commit();
        let mut state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        state.gov.voting_asset_id = asset.clone();
        state.gov.citizenship_asset_id = asset.clone();
        state.gov.citizenship_bond_amount = Quantity::from(BOND);
        state.gov.citizenship_escrow_account = escrow.clone();
        state.gov.bond_escrow_account = escrow.clone();
        state.gov.slash_receiver_account = slashed;
        state.gov.min_bond_amount = Quantity::from(4_u64);
        state.gov.min_enactment_delay = NOTICE;
        state.gov.window_span = SPAN;
        state.gov.conviction_step_blocks = 10;
        state.gov.max_conviction = 4;
        state.gov.approval_threshold_q_num = 1;
        state.gov.approval_threshold_q_den = 2;
        state.gov.min_turnout = 1;
        state.gov.plain_voting_enabled = true;
        Self {
            state,
            height: 1,
            ann,
            ben,
            outsider,
            escrow,
            asset,
        }
    }

    fn select(&self) {
        activate_additions_for_testing(&self.state.world, CITIZEN_REFERENDA.module)
            .expect("select citizen referenda");
    }

    /// A ledger that selects the addition, where Ann and Ben are citizens.
    fn with_citizens() -> Self {
        Self::with_room_for(None)
    }

    /// The same ledger, which retains at most `ballots` public ballots.
    fn with_room_for(ballots: Option<u32>) -> Self {
        let mut ledger = Self::founded(ballots);
        ledger.select();
        for citizen in [ledger.ann.clone(), ledger.ben.clone()] {
            ledger.register(&citizen);
        }
        ledger
    }

    /// Execute `step` in the next block, and keep its effects if it succeeds.
    fn block<R>(
        &mut self,
        step: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.height += 1;
        let header = BlockHeader::new(
            NonZeroU64::new(self.height).expect("height"),
            self.state.view().latest_block_hash(),
            None,
            self.height * 1_000,
            0,
        );
        let mut block = self.state.block(header);
        let result = {
            let mut stx = block.transaction_for_fastpq_protocol_testing();
            let result = step(&mut stx);
            if result.is_ok() {
                stx.apply();
            }
            result
        };
        block
            .commit_world_overlay_for_testing()
            .expect("commit test block");
        result
    }

    /// Whether the next block would accept the instruction. Nothing is committed.
    fn accepts(&self, signer: &AccountId, instruction: &InstructionBox) -> bool {
        let header = BlockHeader::new(
            NonZeroU64::new(self.height + 1).expect("height"),
            self.state.view().latest_block_hash(),
            None,
            (self.height + 1) * 1_000,
            0,
        );
        let mut block = self.state.block(header);
        let mut stx = block.transaction_for_fastpq_protocol_testing();
        instruction.clone().execute(signer, &mut stx).is_ok()
    }

    /// What `voter` can do in referendum `id` in the next block.
    fn advice(&self, id: &str, voter: &AccountId) -> PlainBallotAdvice {
        plain_ballot_advice(
            &self.state.world.view(),
            &self.state.gov,
            &id.to_owned(),
            &self.referendum(id).expect("referendum"),
            voter,
            self.height + 1,
        )
        .expect("ballot advice")
    }

    /// Let `signer` execute one instruction through the handler that the selection names.
    fn run(
        &mut self,
        signer: &AccountId,
        instruction: impl Into<InstructionBox>,
    ) -> Result<(), Error> {
        let instruction = instruction.into();
        self.block(|stx| instruction.execute(signer, stx))
    }

    #[track_caller]
    fn ok(&mut self, signer: &AccountId, instruction: impl Into<InstructionBox>) {
        let instruction = instruction.into();
        let shown = format!("{instruction:?}");
        if let Err(error) = self.run(signer, instruction) {
            panic!("{shown} must succeed: {}", whole(&error));
        }
    }

    #[track_caller]
    fn refused(
        &mut self,
        signer: &AccountId,
        instruction: impl Into<InstructionBox>,
        reason: &str,
    ) {
        let instruction = instruction.into();
        let shown = format!("{instruction:?}");
        let error = self
            .run(signer, instruction)
            .expect_err(&format!("{shown} must fail"));
        let error = whole(&error);
        assert!(
            error.contains(reason),
            "{shown}: expected `{reason}`, got `{error}`"
        );
    }

    /// Commit empty blocks until the next one has `height`.
    fn before(&mut self, height: u64) {
        while self.height + 1 < height {
            self.block(|_| Ok(())).expect("empty block");
        }
    }

    fn register(&mut self, citizen: &AccountId) {
        self.ok(
            citizen,
            RegisterCitizen {
                owner: citizen.clone(),
                amount: Quantity::from(BOND),
            },
        );
    }

    /// A creation that the next block can include, with the shortest notice.
    fn draft(&self, id: &str) -> CreateCitizenReferendumV1 {
        let start_height = self.height + 1 + NOTICE;
        CreateCitizenReferendumV1 {
            referendum_id: id.to_owned(),
            title: "Park hours".to_owned(),
            question: "Open the park at six?".to_owned(),
            details_digest: Some(Hash::new(b"plan")),
            start_height,
            end_height: start_height + SPAN - 1,
        }
    }

    fn referendum(&self, id: &str) -> Option<GovernanceReferendumRecord> {
        self.state
            .world
            .view()
            .governance_referenda()
            .get(id)
            .cloned()
    }

    fn bond_blockers(&self, citizen: &AccountId) -> Vec<CitizenshipBondBlockerV1> {
        citizenship_bond_blockers(&self.state.world.view(), citizen, self.height + 1).collect()
    }

    fn balance(&self, owner: &AccountId) -> Quantity {
        self.state
            .world
            .view()
            .assets()
            .get(&AssetId::new(self.asset.clone(), owner.clone()))
            .map_or_else(Quantity::zero, |asset| asset.clone().into_inner())
    }

    /// The author's latest referendum.
    fn latest(&self, author: &AccountId) -> Option<String> {
        let view = self.state.world.view();
        view.citizen_referendum_proposers().get(author).cloned()
    }

    fn author(&self, id: &str) -> AccountId {
        let view = self.state.world.view();
        let row = view.citizen_referenda().get(id).expect("citizen row");
        row.proposer.clone()
    }

    fn rows(&self) -> [usize; 3] {
        let view = self.state.world.view();
        [
            view.governance_referenda().len(),
            view.citizen_referenda().len(),
            view.citizen_referendum_proposers().len(),
        ]
    }
}

fn vote(id: &str, owner: &AccountId, direction: u8) -> CastPlainBallot {
    CastPlainBallot {
        referendum_id: id.to_owned(),
        owner: owner.clone(),
        amount: Quantity::from(4_u64),
        duration_blocks: 10,
        direction,
    }
}

fn raise(id: &str, owner: &AccountId) -> UpdatePlainConviction {
    UpdatePlainConviction {
        referendum_id: id.to_owned(),
        owner: owner.clone(),
        amount: Quantity::from(9_u64),
        duration_blocks: 10,
    }
}

/// Give `owner` the key of `seed`. The account then has the ID `account(seed)`.
fn rekey(owner: &AccountId, seed: u8) -> ReplaceAccountController {
    ReplaceAccountController {
        account: owner.clone(),
        new_controller: controller(seed),
    }
}

fn exact_permission(id: &str) -> Permission {
    CanSubmitGovernanceBallot {
        referendum_id: id.to_owned(),
    }
    .into()
}

#[test]
fn citizens_carry_a_referendum_from_creation_to_its_decision() {
    let mut ledger = Ledger::with_citizens();
    let [ann, ben, outsider] = [&ledger.ann, &ledger.ben, &ledger.outsider].map(AccountId::clone);
    let draft = ledger.draft("park");
    let (start, end) = (draft.start_height, draft.end_height);
    ledger.ok(&ann, draft.clone());

    let record = ledger.referendum("park").expect("referendum");
    assert_eq!((record.h_start, record.h_end), (start, end));
    assert_eq!(record.status, GovernanceReferendumStatus::Proposed);
    assert_eq!(record.mode, GovernanceReferendumMode::Plain);
    let words = ledger
        .state
        .world
        .view()
        .citizen_referenda()
        .get("park")
        .cloned()
        .expect("citizen row");
    assert_eq!(
        words,
        CitizenReferendumV1 {
            proposer: ann.clone(),
            title: draft.title,
            question: draft.question,
            details_digest: draft.details_digest,
            created_at_height: start - NOTICE,
        }
    );

    ledger.refused(&ben, vote("park", &ben, 0), "");
    ledger.before(start);
    ledger.refused(
        &outsider,
        vote("park", &outsider, 0),
        "citizenship bond required",
    );
    ledger.ok(&ben, vote("park", &ben, 0));
    ledger.refused(&ben, vote("park", &ann, 0), "owner must equal authority");
    ledger.refused(&outsider, raise("park", &outsider), "existing plain ballot");
    ledger.ok(&ben, raise("park", &ben));
    assert_eq!(
        ledger.referendum("park").expect("referendum").status,
        GovernanceReferendumStatus::Open
    );
    assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE - BOND - 9));

    // A voter stays bound until the referendum closes, and so does the proposer.
    ledger.refused(
        &ben,
        UnregisterCitizen { owner: ben.clone() },
        "governance ballot is active",
    );
    assert_eq!(
        ledger.bond_blockers(&ben),
        [CitizenshipBondBlockerV1::OpenReferendumBallot(
            "park".to_owned()
        )]
    );
    let second = ledger.draft("second");
    ledger.refused(&ann, second, "`park` has not closed");

    ledger.before(end + 1);
    // The start of the next block closes the referendum, so that block releases the bond.
    let ending = ledger.referendum("park").expect("referendum");
    assert_eq!(ending.status, GovernanceReferendumStatus::Open);
    assert!(!ending.is_closed_at(end) && ending.is_closed_at(end + 1));
    assert_eq!(ledger.bond_blockers(&ben), []);
    ledger.block(|_| Ok(())).expect("closing block");
    let closed = ledger.referendum("park").expect("referendum");
    assert_eq!(closed.status, GovernanceReferendumStatus::Closed);
    let PlainVotingResultV1::Decided(decision) = closed.plain_result else {
        panic!("a closed public referendum has a decision");
    };
    // Nine whole units are 900 cents: floor(sqrt(900)) = 30, times two for one conviction step.
    assert_eq!(
        (decision.approve, decision.reject, decision.abstain),
        (60, 0, 0)
    );
    assert!(decision.approved);

    // The sweep returns the voting bond after the lock expires, and the citizen can leave.
    ledger.before(ledger.height + 20);
    assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE - BOND));
    assert_eq!(ledger.bond_blockers(&ben), []);
    ledger.ok(&ben, UnregisterCitizen { owner: ben.clone() });
    assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE));
    assert_eq!(ledger.balance(&ledger.escrow), Quantity::from(BOND));
    let second = ledger.draft("second");
    ledger.ok(&ann, second);
    assert_eq!(ledger.rows(), [2, 2, 1]);
}

#[test]
fn creation_checks_the_proposer_the_words_and_the_window() {
    let mut ledger = Ledger::with_citizens();
    let (ann, outsider) = (ledger.ann.clone(), ledger.outsider.clone());
    let draft = ledger.draft("park");
    ledger.refused(&outsider, draft, "only a citizen at the configured bond");

    type Edit = fn(&mut CreateCitizenReferendumV1);
    let cases: [(Edit, &str); 11] = [
        (
            |d| d.referendum_id = "a/b".to_owned(),
            "governance selector",
        ),
        (|d| d.referendum_id = "ab".repeat(32), "proposal identifier"),
        (|d| d.title.clear(), "title must have"),
        (|d| d.question = "q".repeat(2_001), "question must have"),
        (|d| d.title.push('\u{202e}'), "text-direction"),
        (|d| d.start_height -= 1, "start_height must be"),
        (|d| d.start_height = 1, "start_height must be"),
        (
            |d| {
                d.start_height += SPAN;
                d.end_height += SPAN;
            },
            "start_height must be",
        ),
        (|d| d.end_height += 1, "voting window must have"),
        (|d| d.end_height = d.start_height, "voting window must have"),
        (
            |d| d.end_height = d.start_height - 1,
            "voting window must have",
        ),
    ];
    for (edit, reason) in cases {
        let mut draft = ledger.draft("park");
        edit(&mut draft);
        ledger.refused(&ann, draft, reason);
    }
    assert_eq!(ledger.rows(), [0, 0, 0]);
}

#[test]
fn creation_refuses_a_selector_that_another_record_uses() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
    ledger
        .block(|stx| {
            stx.world.elections.insert(
                "election".to_owned(),
                crate::state::ElectionState::default(),
            );
            let lock = crate::state::GovernanceLockRecord {
                owner: ann.clone(),
                amount: Quantity::from(4_u64),
                slashed: Quantity::zero(),
                expiry_height: 1_000,
                direction: 0,
                duration_blocks: 10,
                custody: crate::state::GovernanceLockCustody {
                    escrowed: true,
                    asset_definition_id: stx.gov.voting_asset_id.clone(),
                    bond_escrow_account: stx.gov.bond_escrow_account.clone(),
                    slash_receiver_account: stx.gov.slash_receiver_account.clone(),
                },
            };
            stx.world.put_governance_locks(
                "locks".to_owned(),
                crate::state::GovernanceLocksForReferendum {
                    locks: [(ann.clone(), lock)].into(),
                },
            );
            Ok(())
        })
        .expect("occupied selectors");
    let draft = ledger.draft("park");
    ledger.ok(&ann, draft);
    for id in ["park", "election", "locks"] {
        let draft = ledger.draft(id);
        ledger.refused(&ben, draft, "already used");
    }
    assert_eq!(ledger.rows(), [1, 1, 1]);
}

#[test]
fn creation_follows_the_plain_voting_switch_and_freezes_the_policy() {
    let mut ledger = Ledger::with_citizens();
    let ann = ledger.ann.clone();
    ledger.state.gov.plain_voting_enabled = false;
    let draft = ledger.draft("park");
    ledger.refused(&ann, draft, "plain voting mode disabled");
    ledger.state.gov.plain_voting_enabled = true;
    let draft = ledger.draft("park");
    ledger.ok(&ann, draft);

    let frozen = ledger.referendum("park").expect("referendum");
    let policy = frozen.plain_policy().expect("frozen policy").clone();
    assert_eq!(policy.asset_definition_id, ledger.asset);
    assert_eq!(policy.asset_scale, 2);
    assert_eq!(
        (policy.conviction_step_blocks, policy.max_conviction),
        (10, 4)
    );
    assert_eq!(policy.minimum_bond, Quantity::from(4_u64));
    assert_eq!(policy.bond_escrow_account, ledger.escrow);
    ledger.state.gov.max_conviction = 9;
    ledger.block(|_| Ok(())).expect("block under a new policy");
    assert_eq!(
        ledger
            .referendum("park")
            .expect("referendum")
            .plain_policy()
            .expect("frozen policy"),
        &policy
    );
}

#[test]
fn keyless_asset_resolution_never_substitutes_the_original_voting_asset() {
    let mut ledger = Ledger::unselected();
    ledger.state.gov.citizenship_asset_id =
        iroha_config::parameters::actual::Governance::default().voting_asset_id;
    assert_ne!(ledger.state.gov.citizenship_asset_id, ledger.asset);
    assert!(ledger.block(|stx| frozen_policy(stx, true)).is_err());
    let original = ledger
        .block(|stx| frozen_policy(stx, false))
        .expect("original policy still uses its registered voting asset");
    assert_eq!(original.asset_definition_id, ledger.asset);
    assert_eq!(original.asset_scale, 2);
}

#[test]
fn keyless_ballot_escrow_is_created_once_and_does_not_hold_citizenship_bonds() {
    use crate::runtime::{
        catalog::additions::CITIZEN_REFERENDA_KEYLESS, citizen_referenda_keyless_custody,
    };
    let mut ledger = Ledger::unselected();
    let ann = ledger.ann.clone();
    let ben = ledger.ben.clone();
    // TAIRA's original voting definition is absent and its old custody roles coincide.
    ledger.state.gov.voting_asset_id =
        iroha_config::parameters::actual::Governance::default().voting_asset_id;
    assert_ne!(ledger.state.gov.voting_asset_id, ledger.asset);
    ledger.state.gov.slash_receiver_account = ledger.escrow.clone();
    ledger.register(&ann);
    ledger.register(&ben);
    let old_escrow = ledger.escrow.clone();
    let original_balance = ledger.balance(&old_escrow);
    activate_additions_for_testing(&ledger.state.world, CITIZEN_REFERENDA_KEYLESS.module)
        .expect("select keyless citizen referenda");
    let (escrow, receiver) =
        citizen_referenda_keyless_custody(ledger.state.world.view().runtime_selection())
            .expect("complete selection")
            .expect("protocol custody");
    assert_ne!(escrow, old_escrow);
    assert_ne!(receiver, old_escrow);
    for role in [&escrow, &receiver] {
        let draft = ledger.draft("park");
        let refusal = ledger
            .block(|stx| {
                stx.world
                    .account_controllers
                    .insert(role.clone(), controller(91));
                draft.execute(&ann, stx)
            })
            .expect_err("a controller on either protocol role invalidates custody");
        assert!(whole(&refusal).contains("distinct protocol accounts"));
    }
    let mut invalid = ledger.draft("park");
    invalid.end_height = invalid.start_height - 1;
    assert!(ledger.run(&ann, invalid).is_err());
    for account in [&escrow, &receiver] {
        assert!(ledger.state.world.view().account(account).is_err());
    }
    let draft = ledger.draft("park");
    let start = draft.start_height;
    ledger.ok(&ann, draft);
    let created = ledger.referendum("park").expect("referendum");
    let policy = created.plain_policy().expect("frozen policy");
    assert_eq!(policy.asset_definition_id, ledger.asset);
    assert_eq!(policy.asset_scale, 2);
    assert_eq!(policy.bond_escrow_account, escrow);
    assert_eq!(policy.slash_receiver_account, receiver);
    for account in [&escrow, &receiver] {
        let world = ledger.state.world.view();
        assert!(world.account(account).is_ok());
        assert!(world.account_controller(account).is_none());
        assert_eq!(ledger.balance(account), Quantity::zero());
    }
    ledger.before(start);
    ledger.ok(&ben, vote("park", &ben, 0));
    assert_eq!(ledger.balance(&escrow), Quantity::from(4_u64));
    // Reusing the protocol accounts may not overwrite an existing lock or its balance.
    let other = ledger.draft("library");
    ledger.ok(&ben, other);
    ledger.ok(&ben, raise("park", &ben));
    assert_eq!(ledger.balance(&escrow), Quantity::from(9_u64));
    assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE - BOND - 9));
    assert_eq!(ledger.balance(&old_escrow), original_balance);
    assert_eq!(ledger.state.gov.bond_escrow_account, old_escrow);
    assert_eq!(ledger.state.gov.slash_receiver_account, old_escrow);
    ledger.before(ledger.height + 20);
    assert_eq!(ledger.balance(&escrow), Quantity::zero());
    assert_eq!(ledger.balance(&receiver), Quantity::zero());
    assert_eq!(ledger.balance(&old_escrow), original_balance);
    assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE - BOND));
}

/// A configured bond of zero is not citizenship.
#[test]
fn a_zero_bond_still_needs_a_citizenship_record() {
    let mut ledger = Ledger::with_citizens();
    ledger.state.gov.citizenship_bond_amount = Quantity::zero();
    let (ann, outsider) = (ledger.ann.clone(), ledger.outsider.clone());
    let draft = ledger.draft("park");
    ledger.refused(&outsider, draft, "only a citizen");
    let draft = ledger.draft("park");
    let start = draft.start_height;
    ledger.ok(&ann, draft);
    ledger.before(start);
    ledger.refused(
        &outsider,
        vote("park", &outsider, 1),
        "citizenship bond required",
    );
}

/// Citizenship below a bond that the network has raised gives no right.
#[test]
fn a_bond_below_the_configured_one_neither_creates_nor_votes() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
    let draft = ledger.draft("park");
    let start = draft.start_height;
    ledger.ok(&ann, draft);
    ledger.before(start);
    ledger.state.gov.citizenship_bond_amount = Quantity::from(BOND + 1);
    let draft = ledger.draft("second");
    ledger.refused(&ben, draft, "only a citizen at the configured bond");
    ledger.refused(&ben, vote("park", &ben, 0), "citizenship bond required");
    ledger.state.gov.citizenship_bond_amount = Quantity::from(BOND);
    ledger.ok(&ben, vote("park", &ben, 0));
}

#[test]
fn a_permission_neither_replaces_citizenship_nor_loses_its_first_meaning() {
    for selected in [false, true] {
        let mut ledger = Ledger::unselected();
        let (ann, ben, outsider) = (
            ledger.ann.clone(),
            ledger.ben.clone(),
            ledger.outsider.clone(),
        );
        for citizen in [&ann, &ben] {
            ledger.register(citizen);
        }
        if selected {
            ledger.select();
        }
        // A referendum that no citizen created.
        ledger
            .block(|stx| {
                let policy = frozen_policy(stx, false)?;
                stx.world.governance_referenda.insert(
                    "council".to_owned(),
                    GovernanceReferendumRecord {
                        h_start: 1,
                        h_end: 9,
                        status: GovernanceReferendumStatus::Open,
                        mode: GovernanceReferendumMode::Plain,
                        plain_context: PlainVotingContextV1::Conviction(policy),
                        plain_result: PlainVotingResultV1::Pending,
                    },
                );
                stx.world
                    .account_permissions
                    .insert(ben.clone(), BTreeSet::from([exact_permission("council")]));
                stx.world.account_permissions.insert(
                    outsider.clone(),
                    BTreeSet::from([exact_permission("council"), exact_permission("park")]),
                );
                Ok(())
            })
            .expect("council referendum");
        let exact = "exact CanSubmitGovernanceBallot target required";
        ledger.refused(&ann, vote("council", &ann, 0), exact);
        ledger.ok(&ben, vote("council", &ben, 0));
        ledger.ok(&ben, raise("council", &ben));

        let draft = ledger.draft("park");
        if selected {
            let start = draft.start_height;
            ledger.ok(&ann, draft);
            ledger.before(start);
            ledger.refused(
                &outsider,
                vote("park", &outsider, 0),
                "citizenship bond required",
            );
            ledger.ok(&ann, vote("park", &ann, 1));
        } else {
            ledger.refused(&ann, draft, "not");
            assert_eq!(ledger.rows(), [1, 0, 0]);
        }
    }
}

#[test]
fn refusals_are_reported_in_the_order_a_person_can_act_on_them() {
    let mut ledger = Ledger::unselected();
    let (ann, outsider) = (ledger.ann.clone(), ledger.outsider.clone());
    let refusal = |ledger: &Ledger, account: &AccountId| {
        creation_refusal(
            &ledger.state.world.view(),
            &ledger.state.gov,
            account,
            ledger.height + 1,
        )
        .expect("selection")
    };
    assert_eq!(
        refusal(&ledger, &ann),
        Some(CitizenReferendumRefusal::NotSelected)
    );
    ledger.select();
    assert_eq!(
        refusal(&ledger, &ann),
        Some(CitizenReferendumRefusal::CitizenshipRequired)
    );
    ledger.register(&ann);
    assert_eq!(refusal(&ledger, &ann), None);
    let draft = ledger.draft("park");
    ledger.ok(&ann, draft);
    assert_eq!(
        refusal(&ledger, &ann),
        Some(CitizenReferendumRefusal::ActiveReferendum(
            "park".to_owned()
        ))
    );
    ledger.state.gov.plain_voting_enabled = false;
    assert_eq!(
        refusal(&ledger, &outsider),
        Some(CitizenReferendumRefusal::PlainVotingDisabled)
    );
}

#[test]
fn windows_stay_usable_for_every_configured_notice_and_span() {
    let windows = |notice, span, height| {
        let governance = Governance {
            min_enactment_delay: notice,
            window_span: span,
            ..Governance::default()
        };
        CitizenReferendumWindows::at(&governance, height)
    };
    for (notice, span) in [(0, 0), (0, 1), (1, 1), (50, 3_600), (3_600, 50)] {
        let window = windows(notice, span, 7);
        assert!(window.earliest_start > 7, "{notice} {span}");
        assert!(
            window.earliest_start <= window.latest_start,
            "{notice} {span}"
        );
        assert!(window.minimum_blocks >= 1 && window.minimum_blocks <= window.maximum_blocks);
        let shortest = window.minimum_blocks - 1;
        for (start, allowed) in [
            (window.earliest_start - 1, false),
            (window.earliest_start, true),
            (window.latest_start, true),
            (window.latest_start + 1, false),
        ] {
            assert_eq!(
                window.check(start, start + shortest).is_ok(),
                allowed,
                "{notice} {span} {start}"
            );
        }
        let longest = window.earliest_start + window.maximum_blocks - 1;
        assert!(window.check(window.earliest_start, longest).is_ok());
        assert!(window.check(window.earliest_start, longest + 1).is_err());
    }
    let last = windows(50, 3_600, u64::MAX);
    assert_eq!(last.earliest_start, u64::MAX);
    assert!(last.check(u64::MAX, u64::MAX).is_err());
    assert!(windows(1, u64::MAX, 7).check(9, 8).is_err());
}

/// A new key does not free an author from the open referendum.
#[test]
fn a_replaced_key_takes_over_the_authorship() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
    let first = ledger.draft("first");
    let first_end = first.end_height;
    ledger.ok(&ann, first);
    ledger.before(first_end + 1);
    let park = ledger.draft("park");
    let end = park.end_height;
    ledger.ok(&ann, park);
    let lights = ledger.draft("lights");
    ledger.ok(&ben, lights);

    ledger.ok(&ann, rekey(&ann, 21));
    let new = account(21);
    assert_eq!(ledger.latest(&ann), None);
    assert_eq!(ledger.latest(&new).as_deref(), Some("park"));
    assert_eq!(ledger.author("first"), new);
    assert_eq!(ledger.author("park"), new);
    assert_eq!(ledger.author("lights"), ben);
    assert_eq!(ledger.latest(&ben).as_deref(), Some("lights"));
    assert_eq!(ledger.rows(), [3, 3, 2]);
    let second = ledger.draft("second");
    ledger.refused(&new, second, "`park` has not closed");
    // Another change of key moves the rows again.
    ledger.ok(&new, rekey(&new, 22));
    let newest = account(22);
    let second = ledger.draft("second");
    ledger.refused(&newest, second, "`park` has not closed");
    assert_eq!(ledger.author("park"), newest);

    ledger.before(end + 1);
    let second = ledger.draft("second");
    ledger.ok(&newest, second);
    assert_eq!(ledger.latest(&newest).as_deref(), Some("second"));
}

/// A proposer has one row, so two open referenda cannot meet under one ID.
#[test]
fn a_key_whose_account_has_an_open_referendum_cannot_replace_another() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
    let new = account(21);
    let park = ledger.draft("park");
    ledger.ok(&ann, park);
    let lights = ledger.draft("lights");
    let end = lights.end_height;
    ledger.ok(&ben, lights);
    // No instruction leaves a row behind for an absent account; a bad import could.
    ledger
        .block(|stx| {
            stx.world
                .citizen_referendum_proposers
                .insert(new.clone(), "lights".to_owned());
            Ok(())
        })
        .expect("stray row");
    let rows = ledger.rows();
    ledger.refused(&ann, rekey(&ann, 21), "`lights` has not closed");
    assert_eq!(ledger.rows(), rows);
    assert_eq!(ledger.latest(&ann).as_deref(), Some("park"));
    assert_eq!(ledger.latest(&new).as_deref(), Some("lights"));
    assert_eq!(ledger.author("park"), ann);
    let view = ledger.state.world.view();
    assert!(view.accounts().get(&ann).is_some() && view.accounts().get(&new).is_none());
    assert!(view.citizens().get(&ann).is_some());
    drop(view);

    ledger.before(end + 1);
    ledger.ok(&ann, rekey(&ann, 21));
    assert_eq!(ledger.latest(&new).as_deref(), Some("park"));
    assert_eq!(ledger.author("park"), new);
    assert_eq!(ledger.author("lights"), ben);
}

/// A new key takes the ballot along, so it neither votes again nor loses its bond.
#[test]
fn a_replaced_key_keeps_its_one_ballot() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
    let draft = ledger.draft("park");
    let (start, end) = (draft.start_height, draft.end_height);
    ledger.ok(&ann, draft);
    ledger.before(start);
    ledger.ok(&ben, vote("park", &ben, 0));

    ledger.ok(&ben, rekey(&ben, 21));
    let new = account(21);
    assert!(ledger.advice("park", &new).update);
    ledger.refused(&new, vote("park", &new, 0), "use UpdatePlainConviction");
    ledger.refused(
        &new,
        UnregisterCitizen { owner: new.clone() },
        "governance ballot is active",
    );
    ledger.ok(&new, raise("park", &new));
    let view = ledger.state.world.view();
    let ballots = &view.governance_locks().get("park").expect("ballots").locks;
    assert_eq!(ballots.keys().collect::<Vec<_>>(), [&new]);
    assert_eq!(ballots[&new].owner, new);
    drop(view);

    ledger.before(end + 2);
    let closed = ledger.referendum("park").expect("referendum");
    let PlainVotingResultV1::Decided(decision) = closed.plain_result else {
        panic!("a closed public referendum has a decision");
    };
    assert_eq!(
        (decision.approve, decision.reject, decision.abstain),
        (60, 0, 0)
    );
    ledger.before(ledger.height + 20);
    ledger.ok(&new, UnregisterCitizen { owner: new.clone() });
    assert_eq!(ledger.balance(&new), Quantity::from(BALANCE));
}

/// One bond backs one open referendum, and the ledger never forgets who asked.
#[test]
fn an_author_keeps_the_bond_until_the_close_and_the_account_afterwards() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben, outsider) = (
        ledger.ann.clone(),
        ledger.ben.clone(),
        ledger.outsider.clone(),
    );
    let draft = ledger.draft("park");
    let end = draft.end_height;
    ledger.ok(&ben, draft);
    // Ben has no ballot. Only the authorship holds the bond.
    while ledger.height < end {
        ledger.refused(
            &ben,
            UnregisterCitizen { owner: ben.clone() },
            "referendum `park` has not closed",
        );
    }
    ledger.ok(&ben, UnregisterCitizen { owner: ben.clone() });
    assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE));
    assert_eq!(
        ledger.referendum("park").expect("referendum").status,
        GovernanceReferendumStatus::Closed
    );
    ledger.ok(&ann, UnregisterCitizen { owner: ann.clone() });

    ledger.refused(
        &ben,
        Unregister::account(ben.clone()),
        "it created citizen referendum `park`",
    );
    ledger.ok(&outsider, Unregister::account(outsider.clone()));
    assert_eq!(ledger.author("park"), ben);
}

/// The start of a block advances every status that `is_closed_at` announces for that block, so
/// the ledger's test of the stored status and a reader's test of the height never differ.
#[test]
fn a_reader_knows_before_each_block_whether_it_releases_a_bond() {
    let mut ledger = Ledger::with_citizens();
    let (ann, ben, author) = (
        ledger.ann.clone(),
        ledger.ben.clone(),
        ledger.outsider.clone(),
    );
    ledger.register(&author);
    let draft = ledger.draft("park");
    let (start, end) = (draft.start_height, draft.end_height);
    ledger.ok(&author, draft);
    ledger.before(start);
    ledger.ok(&ben, vote("park", &ben, 0));
    // Ann has a ballot in a referendum of the other mode, which closes two blocks later.
    ledger
        .block(|stx| {
            stx.world.governance_referenda.insert(
                "sealed".to_owned(),
                GovernanceReferendumRecord {
                    h_start: start,
                    h_end: end + 2,
                    status: GovernanceReferendumStatus::Open,
                    mode: GovernanceReferendumMode::Zk,
                    plain_context: PlainVotingContextV1::NotApplicable,
                    plain_result: PlainVotingResultV1::NotApplicable,
                },
            );
            let ballots = stx.world.governance_locks.get("park").expect("ballots");
            let mut lock = ballots.locks[&ben].clone();
            lock.owner = ann.clone();
            stx.world.put_governance_locks(
                "sealed".to_owned(),
                crate::state::GovernanceLocksForReferendum {
                    locks: [(ann.clone(), lock)].into(),
                },
            );
            Ok(())
        })
        .expect("sealed referendum");

    let mut last_refusal = [0; 3];
    while ledger.height < end + 3 {
        for (index, citizen) in [&author, &ben, &ann].into_iter().enumerate() {
            let next = ledger.height + 1;
            let read = ledger.bond_blockers(citizen).is_empty();
            let leave = UnregisterCitizen {
                owner: citizen.clone(),
            };
            let accepted = ledger.accepts(citizen, &leave.into());
            assert_eq!(accepted, read, "citizen {index} in block {next}");
            if !accepted {
                last_refusal[index] = next;
            }
        }
        ledger.block(|_| Ok(())).expect("empty block");
    }
    assert_eq!(last_refusal, [end, end, end + 2]);
}

/// The rules above read empty tables and write nothing where no root selects the addition.
#[test]
fn a_root_without_the_addition_rekeys_and_releases_as_before() {
    let mut ledger = Ledger::unselected();
    let ben = ledger.ben.clone();
    let new = account(21);
    ledger.register(&ben);
    let steps: [(AccountId, InstructionBox); 3] = [
        (ben.clone(), rekey(&ben, 21).into()),
        (new.clone(), UnregisterCitizen { owner: new.clone() }.into()),
        (new.clone(), Unregister::account(new.clone()).into()),
    ];
    for (signer, instruction) in steps {
        ledger
            .block(|stx| {
                instruction.execute(&signer, stx)?;
                assert_eq!(stx.world.citizen_referenda.touched_entries().len(), 0);
                let proposers = &stx.world.citizen_referendum_proposers;
                assert_eq!(proposers.touched_entries().len(), 0);
                Ok(())
            })
            .expect("a citizen can change the key and leave");
    }
    assert_eq!(ledger.rows(), [0, 0, 0]);
}

/// The ballot that an advice describes, with this bond and lock.
fn advised(id: &str, voter: &AccountId, update: bool, amount: u64, blocks: u64) -> InstructionBox {
    if update {
        UpdatePlainConviction {
            referendum_id: id.to_owned(),
            owner: voter.clone(),
            amount: Quantity::from(amount),
            duration_blocks: blocks,
        }
        .into()
    } else {
        CastPlainBallot {
            referendum_id: id.to_owned(),
            owner: voter.clone(),
            amount: Quantity::from(amount),
            duration_blocks: blocks,
            direction: 0,
        }
        .into()
    }
}

/// The shortest lock is one conviction step or the rest of the window, whichever is longer.
#[test]
fn ballot_advice_is_exactly_what_the_next_block_accepts() {
    for step in [2, 10] {
        let mut ledger = Ledger::with_citizens();
        ledger.state.gov.conviction_step_blocks = step;
        let [ann, ben, outsider] =
            [&ledger.ann, &ledger.ben, &ledger.outsider].map(AccountId::clone);
        let draft = ledger.draft("park");
        let (start, end) = (draft.start_height, draft.end_height);
        let cast_height = start + 2;
        let cast_blocks = step.max(end - cast_height);
        ledger.ok(&ann, draft);
        let mut seen = BTreeSet::new();
        while ledger.height <= end {
            for voter in [&ann, &ben, &outsider] {
                let PlainBallotAdvice {
                    refusal,
                    at_capacity,
                    update,
                    minimum_amount,
                    minimum_duration_blocks: blocks,
                } = ledger.advice("park", voter);
                assert!(!at_capacity);
                assert_eq!(minimum_amount, Quantity::from(4_u64));
                if update {
                    assert_eq!(blocks, cast_blocks, "an update retains Ann's original lock");
                } else {
                    assert_eq!(blocks, step.max(end.saturating_sub(ledger.height + 1)));
                }
                let try_ballot = |amount, blocks| {
                    ledger.accepts(voter, &advised("park", voter, update, amount, blocks))
                };
                // An update must also raise something.
                assert_eq!(
                    try_ballot(4 + u64::from(update), blocks),
                    refusal.is_none(),
                    "{refusal:?} {update} {blocks} after height {}",
                    ledger.height
                );
                assert!(!try_ballot(3, blocks + 1));
                assert!(!try_ballot(5, blocks - 1));
                seen.insert(format!("{refusal:?}/{update}"));
            }
            if ledger.height + 1 == cast_height {
                let blocks = ledger.advice("park", &ann).minimum_duration_blocks;
                assert_eq!(blocks, cast_blocks);
                ledger.ok(&ann, advised("park", &ann, false, 4, blocks));
            } else {
                ledger.block(|_| Ok(())).expect("empty block");
            }
        }
        assert_eq!(
            seen.into_iter().collect::<Vec<_>>(),
            [
                "None/false",
                "None/true",
                "Some(CitizenshipRequired)/false",
                "Some(Closed)/false",
                "Some(Closed)/true",
                "Some(NotOpenYet)/false",
            ]
        );
    }
}

/// Conviction step, maximum conviction, voting blocks and the longest lock that follows from them.
/// Full conviction decides in the first case, the window in the next two, the step in the last.
const LOCKS: [[u64; 4]; 4] = [
    [10, 4, SPAN, 30],
    [2, 3, SPAN, SPAN - 1],
    [3, 1, SPAN, SPAN - 1],
    [10, 1, SPAN, 10],
];

/// A ledger with the referendum `park`, whose next block is the first voting block. Returns the
/// last voting height too.
fn open_park([step, max_conviction, blocks]: [u64; 3]) -> (Ledger, u64) {
    let mut ledger = Ledger::with_citizens();
    ledger.state.gov.window_span = blocks;
    ledger.state.gov.conviction_step_blocks = step;
    ledger.state.gov.max_conviction = max_conviction;
    let ann = ledger.ann.clone();
    let mut draft = ledger.draft("park");
    let start = draft.start_height;
    draft.end_height = start + blocks - 1;
    let end = draft.end_height;
    ledger.ok(&ann, draft);
    ledger.before(start);
    (ledger, end)
}

/// The longest lock is the same in every voting block, for a first ballot and for a raised one.
/// It is never below the shortest lock, and every lock that the wallet offers is accepted: the
/// shortest one, then whole conviction steps up to full conviction.
#[test]
fn the_longest_lock_is_the_same_in_every_voting_block() {
    for [step, max_conviction, blocks, longest] in LOCKS {
        let (mut ledger, end) = open_park([step, max_conviction, blocks]);
        let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
        ledger.ok(&ann, advised("park", &ann, false, 4, longest));
        while ledger.height < end {
            for voter in [&ann, &ben] {
                let advice = ledger.advice("park", voter);
                assert_eq!((advice.refusal, advice.update), (None, voter == &ann));
                let shortest = advice.minimum_duration_blocks;
                assert!(shortest <= longest, "{shortest} {longest}");
                let accepts = |blocks| {
                    ledger.accepts(voter, &advised("park", voter, advice.update, 5, blocks))
                };
                let steps = (1..max_conviction).map(|steps| steps * step);
                for blocks in steps.filter(|blocks| *blocks > shortest) {
                    assert!(accepts(blocks), "{step} {blocks}");
                }
                assert!(accepts(shortest), "{step} {shortest}");
                assert!(accepts(longest), "{step} {longest}");
                assert!(!accepts(longest + 1), "{step} {longest}");
            }
            ledger.block(|_| Ok(())).expect("empty block");
        }
        assert!(ledger.advice("park", &ben).refusal.is_some());
    }
}

/// A lock beyond the limit is an ordinary refusal, also where its last height does not exist.
#[test]
fn a_lock_beyond_the_limit_is_refused() {
    for [step, max_conviction, blocks, longest] in LOCKS {
        let (mut ledger, _) = open_park([step, max_conviction, blocks]);
        let ben = ledger.ben.clone();
        for update in [false, true] {
            for (blocks, reason) in [
                (longest + 1, format!("must be at most {longest}")),
                (u64::MAX / 2, format!("must be at most {longest}")),
                (u64::MAX, String::new()),
            ] {
                let ballot = advised("park", &ben, update, 5 + u64::from(update), blocks);
                ledger.refused(&ben, ballot, &reason);
            }
            assert_eq!(ledger.advice("park", &ben).update, update);
            if !update {
                ledger.ok(&ben, advised("park", &ben, false, 5, longest));
            }
        }
    }
}

/// The limit takes no weight from anybody: a longer lock would count the same.
#[test]
fn a_lock_beyond_full_conviction_adds_no_weight() {
    let (ledger, _) = open_park([10, 4, SPAN]);
    let referendum = ledger.referendum("park").expect("referendum");
    let policy = referendum.plain_policy().expect("policy");
    let weight = |blocks| {
        policy
            .weight(&Quantity::from(9_u64), blocks)
            .expect("ballot weight")
    };
    assert_eq!(longest_lock(policy, &referendum, None), 30);
    // Nine whole units are 900 cents, and floor(sqrt(900)) = 30.
    assert_eq!(weight(30), 30 * 4);
    assert!(weight(29) < weight(30));
    for longer in [31, 300, u64::MAX] {
        assert_eq!(weight(longer), weight(30));
    }
}

/// The ledger can include a ballot later than the block that its voter asked about. In a window
/// longer than full conviction, where the shortest lock changes with every block, this holds too.
#[test]
fn a_ballot_that_a_later_block_includes_is_still_accepted() {
    let (mut ledger, end) = open_park([100, 6, 3_600]);
    let ann = ledger.ann.clone();
    for (update, amount, late) in [(false, 4, 3), (true, 5, 3), (true, 6, 40)] {
        let advice = ledger.advice("park", &ann);
        assert_eq!((advice.refusal, advice.update), (None, update));
        let shortest = advice.minimum_duration_blocks;
        // The update keeps the lock of the first ballot, which was the longest one.
        assert_eq!(shortest, 3_599);
        let ballot = advised("park", &ann, update, amount, shortest);
        ledger.before(ledger.height + 1 + late);
        assert!(end - (ledger.height + 1) < shortest);
        ledger.ok(&ann, ballot);
    }
}

/// A ballot with the longest lock in the last voting block holds its place for the longest time.
/// The ledger releases it after exactly that many blocks.
#[test]
fn the_longest_lock_bounds_how_long_a_place_is_held() {
    for [step, max_conviction, blocks, longest] in LOCKS {
        let (mut ledger, end) = open_park([step, max_conviction, blocks]);
        let ben = ledger.ben.clone();
        let held = |ledger: &Ledger| {
            let view = ledger.state.world.view();
            let locks = view.governance_locks().get("park");
            locks.is_some_and(|locks| locks.locks.contains_key(&ledger.ben))
        };
        ledger.before(end - 1);
        ledger.ok(&ben, advised("park", &ben, false, 4, longest));
        ledger.ok(&ben, advised("park", &ben, true, 5, longest));
        assert_eq!(ledger.height, end);
        ledger.before(end + longest + 1);
        assert!(held(&ledger));
        assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE - BOND - 5));
        ledger.block(|_| Ok(())).expect("releasing block");
        assert_eq!(ledger.height, end + longest + 1);
        assert!(!held(&ledger));
        assert_eq!(ledger.balance(&ben), Quantity::from(BALANCE - BOND));
    }
}

/// The ledger retains a bounded number of public ballots, counted over every referendum and
/// voter. A ballot leaves the count when the start of a block returns its bond: the first block
/// after the lock's last height. The close of the referendum changes nothing.
#[test]
fn a_full_ledger_refuses_new_ballots_until_a_lock_is_released() {
    let mut ledger = Ledger::with_room_for(Some(2));
    let [ann, ben, cy] = [&ledger.ann, &ledger.ben, &ledger.outsider].map(AccountId::clone);
    ledger.register(&cy);
    let park = ledger.draft("park");
    let (start, end) = (park.start_height, park.end_height);
    ledger.ok(&ann, park);
    ledger.before(start);
    ledger.ok(&ann, vote("park", &ann, 0));
    let expiry = start + 10;
    // The ballot at the bound takes the last place.
    assert!(!ledger.advice("park", &ben).at_capacity);
    ledger.ok(&ben, vote("park", &ben, 1));
    let advice = ledger.advice("park", &cy);
    assert_eq!((advice.refusal, advice.at_capacity), (None, true));
    ledger.refused(&cy, vote("park", &cy, 0), CAPACITY);
    // A voter who has a place can raise the ballot, and then keeps the place for longer.
    assert!(!ledger.advice("park", &ben).at_capacity);
    ledger.ok(&ben, raise("park", &ben));

    // Another referendum shares the same places.
    let lights = ledger.draft("lights");
    assert!((lights.start_height..=lights.end_height).contains(&(expiry + 1)));
    let last = lights.end_height;
    ledger.ok(&cy, lights);
    let mut accepted = Vec::new();
    while ledger.height < last {
        let advice = ledger.advice("lights", &cy);
        let blocks = advice.minimum_duration_blocks;
        let ballot = advised("lights", &cy, advice.update, 4, blocks);
        let next = ledger.height + 1;
        let ready = advice.refusal.is_none() && !advice.at_capacity;
        assert_eq!(ledger.accepts(&cy, &ballot), ready, "block {next}");
        if ready {
            accepted.push(next);
        }
        ledger.block(|_| Ok(())).expect("empty block");
    }
    assert_eq!(accepted.first(), Some(&(expiry + 1)));
    assert!(end + 1 < expiry, "the referendum closed long before");
    assert_eq!(ledger.balance(&ann), Quantity::from(BALANCE - BOND));
}

/// A block that cannot return a bond keeps the lock, and with it the place.
#[test]
fn a_lock_that_cannot_be_released_keeps_its_place() {
    let mut ledger = Ledger::with_room_for(Some(1));
    let (ann, ben) = (ledger.ann.clone(), ledger.ben.clone());
    let park = ledger.draft("park");
    let start = park.start_height;
    ledger.ok(&ann, park);
    ledger.before(start);
    ledger.ok(&ann, vote("park", &ann, 0));
    let expiry = start + 10;
    ledger.before(expiry - 5);
    let lights = ledger.draft("lights");
    assert!((lights.start_height..=lights.end_height).contains(&(expiry + 2)));
    ledger.ok(&ben, lights);
    // No instruction takes the bonds away; a bad import could.
    let escrow = AssetId::new(ledger.asset.clone(), ledger.escrow.clone());
    ledger
        .block(|stx| {
            stx.world.assets.remove(escrow);
            Ok(())
        })
        .expect("an empty escrow account");
    ledger.before(expiry + 2);
    let advice = ledger.advice("lights", &ben);
    assert_eq!((advice.refusal, advice.at_capacity), (None, true));
    ledger.refused(&ben, vote("lights", &ben, 0), CAPACITY);
}

#[test]
fn ballot_advice_reports_a_missing_permission_a_slash_and_the_voting_switch() {
    let mut ledger = Ledger::with_citizens();
    let ann = ledger.ann.clone();
    let draft = ledger.draft("park");
    let start = draft.start_height;
    ledger.ok(&ann, draft);
    let copy = ledger.referendum("park").expect("referendum");
    ledger
        .block(|stx| {
            stx.world
                .governance_referenda
                .insert("council".to_owned(), copy);
            Ok(())
        })
        .expect("standalone referendum");
    ledger.before(start);

    let refusal = |ledger: &Ledger| {
        let advice = ledger.advice("council", &ann);
        let ballot = advised(
            "council",
            &ann,
            advice.update,
            5,
            advice.minimum_duration_blocks,
        );
        assert_eq!(ledger.accepts(&ann, &ballot), advice.refusal.is_none());
        advice.refusal
    };
    assert_eq!(
        refusal(&ledger),
        Some(PlainBallotRefusal::PermissionRequired)
    );
    ledger
        .block(|stx| {
            stx.world
                .account_permissions
                .insert(ann.clone(), BTreeSet::from([exact_permission("council")]));
            Ok(())
        })
        .expect("permission");
    assert_eq!(refusal(&ledger), None);
    ledger.ok(&ann, vote("council", &ann, 0));
    assert_eq!(refusal(&ledger), None);
    ledger
        .block(|stx| {
            let mut locks = stx
                .world
                .governance_locks
                .get("council")
                .expect("ballots")
                .clone();
            let lock = locks.locks.get_mut(&ann).expect("Ann's ballot");
            lock.amount = Quantity::from(3_u64);
            lock.slashed = Quantity::one();
            stx.world
                .governance_locks
                .insert("council".to_owned(), locks);
            Ok(())
        })
        .expect("slash");
    assert_eq!(refusal(&ledger), Some(PlainBallotRefusal::Slashed));
    ledger.state.gov.plain_voting_enabled = false;
    assert_eq!(
        refusal(&ledger),
        Some(PlainBallotRefusal::PlainVotingDisabled)
    );
}
