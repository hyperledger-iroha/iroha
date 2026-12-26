//! `GET /v1/gov/citizenship/release` and `UnregisterCitizen` give one answer for every citizen.

use core::num::NonZeroU64;
use std::{collections::BTreeMap, error::Error as _};

use indexmap::IndexSet;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId, Registrable as _,
    account::Account,
    asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::{BlockHeader, consensus::SumeragiRootScope},
    domain::Domain,
    governance::{
        conviction::PlainVotingResultV1,
        types::{
            AbiVersion, ContractAbiHash, ContractCodeHash, DeployContractProposal, ProposalKind,
        },
    },
    isi::governance::UnregisterCitizen,
    nexus::AxtAssetIncarnationV1,
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::{NumericSpec, Quantity};

use super::*;
use crate::{
    governance::{
        parliament::{
            certified_parliament_attempt_for_testing, inviting_parliament_attempt_for_testing,
        },
        parliament_anonymous::AnonymousParliamentAttemptStateV1,
    },
    kura::Kura,
    query::{standalone_plain_test_fixture, store::LiveQueryStore},
    runtime::{activate_additions_for_testing, catalog::additions::CITIZEN_REFERENDA},
    smartcontracts::{Execute as _, isi::domain::monetary_test_support},
    state::{
        CitizenshipRecord, GovernanceLockCustody, GovernanceLockRecord,
        GovernanceLocksForReferendum, GovernanceProposalRecord, GovernanceProposalStatus,
        GovernanceReferendumMode, GovernanceReferendumRecord, GovernanceReferendumStatus, State,
        StateTransaction, World, parameter_cell_block_for_testing, set_parameter_cell_for_testing,
    },
    sumeragi::{lanes::routing, test_chain::crypto_fixture_policy},
};

const BOND: u64 = 50;
/// The latest committed block. It holds every fixture row.
const LATEST: u64 = 59;
/// The block that `UnregisterCitizen` asks for.
const NEXT: u64 = LATEST + 1;

/// How far a referendum is, seen from [`NEXT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Referendum {
    None,
    /// The window reaches past [`NEXT`].
    Open,
    /// The window ends in [`LATEST`], so the start of [`NEXT`] closes the referendum.
    Ending,
    /// Closed, while the voting lock runs on.
    Closed,
}

/// The attempts that refer to a citizen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    None,
    /// An attempt that waits for its members.
    Live,
    /// A certified attempt that the start of [`NEXT`] enacts.
    Enacting,
    /// A certified attempt that a later block enacts.
    Certified,
    /// An attempt of the anonymous family.
    Anonymous,
    LiveAndAnonymous,
}

struct Citizen {
    account: AccountId,
    own: Referendum,
    ballot: Referendum,
    attempt: Attempt,
}

fn account(seed: [u8; 32]) -> AccountId {
    let key = KeyPair::try_from_seed(seed.to_vec(), Algorithm::Ed25519).expect("fixture key");
    AccountId::new(key.public_key().clone())
}

/// The attempt that `anonymous_ballot_http.rs` serves, and the citizens whose bond it holds.
fn anonymous_attempt() -> (AnonymousParliamentAttemptStateV1, Vec<AccountId>) {
    let attempt: AnonymousParliamentAttemptStateV1 = norito::decode_from_bytes(include_bytes!(
        "../../../../../fixtures/governance/anonymous_ballot_http_v1/attempt.nrt"
    ))
    .expect("recorded anonymous attempt");
    // The attempt drew its members from these citizens (`parliament_anonymous::test_driver`).
    let held = (0_u32..40)
        .map(|index| {
            let mut seed = [0x77; 32];
            seed[..4].copy_from_slice(&index.to_be_bytes());
            account(seed)
        })
        .filter(|citizen| attempt.retains_citizenship_bond(citizen))
        .collect();
    (attempt, held)
}

/// Citizens who combine every own referendum, ballot and kind of attempt.
fn citizens(mut anonymous: impl Iterator<Item = AccountId>) -> Vec<Citizen> {
    let referenda = [
        Referendum::None,
        Referendum::Open,
        Referendum::Ending,
        Referendum::Closed,
    ];
    let mut cases = Vec::new();
    for own in referenda {
        for ballot in referenda {
            for attempt in [Attempt::None, Attempt::Live, Attempt::Anonymous] {
                cases.push((own, ballot, attempt));
            }
        }
    }
    cases.push((
        Referendum::Open,
        Referendum::Open,
        Attempt::LiveAndAnonymous,
    ));
    // Three members fill every body of a certified fixture attempt.
    for attempt in [Attempt::Enacting, Attempt::Certified] {
        cases.extend([(Referendum::None, Referendum::None, attempt); 3]);
    }
    let named = cases.into_iter().zip(1_u8..);
    named
        .map(|((own, ballot, attempt), seed)| Citizen {
            account: if matches!(attempt, Attempt::Anonymous | Attempt::LiveAndAnonymous) {
                anonymous.next().expect("one more member")
            } else {
                account([seed; 32])
            },
            own,
            ballot,
            attempt,
        })
        .collect()
}

/// A ledger with one asset for bonds and votes, whose escrow account holds every bond.
fn ledger(citizens: &[Citizen]) -> State {
    let [founder, escrow, slashed] = [[0xE0; 32], [0xE1; 32], [0xE2; 32]].map(account);
    let domain = DomainId::try_new("civic", "universal").expect("domain ID");
    let asset = AssetDefinitionId::derive_from_components(
        domain.clone(),
        "vote".parse().expect("asset name"),
    );
    let bonds = BOND * u64::try_from(citizens.len()).expect("few citizens");
    let mut world = World::with_assets(
        [Domain::new(domain.clone()).build(&founder)],
        citizens
            .iter()
            .map(|citizen| &citizen.account)
            .chain([&founder, &escrow, &slashed])
            .map(|id| Account::new(id.clone()).build(id)),
        [AssetDefinition::new(
            asset.clone(),
            "Vote",
            NumericSpec::fractional(2),
            AssetBalancePolicy::Global,
            Some(domain),
        )
        .build(&founder)],
        [Asset::new(
            AssetId::new(asset.clone(), escrow.clone()),
            Quantity::from(bonds),
        )],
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
    let mut parameters = parameter_cell_block_for_testing(&world).expect("parameter block");
    set_parameter_cell_for_testing(
        &mut parameters,
        routing::test_support::metadata(SumeragiRootScope::Global),
        world.sccp_committee_generations.allocation_budget(),
    )
    .expect("global root scope");
    parameters.commit();
    activate_additions_for_testing(&world, CITIZEN_REFERENDA.module)
        .expect("select citizen referenda");
    let mut state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    state.gov.voting_asset_id = asset.clone();
    state.gov.citizenship_asset_id = asset;
    state.gov.citizenship_bond_amount = Quantity::from(BOND);
    state.gov.citizenship_escrow_account = escrow.clone();
    state.gov.bond_escrow_account = escrow;
    state.gov.slash_receiver_account = slashed;
    state.gov.min_bond_amount = Quantity::from(4_u64);
    state.gov.conviction_step_blocks = 10;
    state.gov.max_conviction = 4;
    state.gov.approval_threshold_q_num = 1;
    state.gov.approval_threshold_q_den = 2;
    state.gov.min_turnout = 1;
    state.gov.plain_voting_enabled = true;
    state
}

fn header(height: u64) -> BlockHeader {
    let height = NonZeroU64::new(height).expect("height");
    BlockHeader::new(height, None, None, height.get() * 1_000, 0)
}

/// Commit the block [`LATEST`] with the rows that `seed` writes.
fn commit_latest(state: &State, seed: impl FnOnce(&mut StateTransaction<'_, '_>)) {
    let mut block = state.block(header(LATEST));
    let mut stx = block.transaction_for_fastpq_protocol_testing();
    seed(&mut stx);
    stx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("commit the fixture rows");
}

/// Write the rows of an anonymous attempt beside the blocks. This root does not select the
/// anonymous family, so a block refuses to write them, and no block start moves the attempt.
fn put_anonymous_rows(
    state: &State,
    id: GovernanceAttemptId,
    attempt: Option<AnonymousParliamentAttemptStateV1>,
) {
    let mut block = state.world.block();
    if let Some(attempt) = attempt {
        block.parliament_anonymous_attempts.insert(id, attempt);
    }
    block.parliament_anonymous_due.insert(id, Vec::new());
    block.commit();
}

fn put_referendum(stx: &mut StateTransaction<'_, '_>, id: &str, state: Referendum) {
    let (h_end, status) = match state {
        Referendum::None => return,
        Referendum::Open => (NEXT + 10, GovernanceReferendumStatus::Proposed),
        Referendum::Ending => (LATEST, GovernanceReferendumStatus::Open),
        Referendum::Closed => (LATEST - 1, GovernanceReferendumStatus::Closed),
    };
    let mut record = GovernanceReferendumRecord {
        h_start: 1,
        h_end,
        // `Closed` needs its decision, which the frozen policy makes below.
        status: GovernanceReferendumStatus::Open,
        mode: GovernanceReferendumMode::Plain,
        plain_context: standalone_plain_test_fixture::context(&stx.gov, 2),
        plain_result: PlainVotingResultV1::Pending,
    };
    if state == Referendum::Closed {
        let policy = record.plain_policy().expect("fixture policy");
        let decision = policy.decide([0; 3]).expect("no ballot");
        record.plain_result = PlainVotingResultV1::Decided(decision);
    }
    record.status = status;
    record.validate_context().expect("valid referendum");
    stx.world.governance_referenda.insert(id.to_owned(), record);
}

fn lock(stx: &StateTransaction<'_, '_>, owner: &AccountId) -> GovernanceLockRecord {
    GovernanceLockRecord {
        owner: owner.clone(),
        amount: Quantity::from(9_u64),
        slashed: Quantity::zero(),
        expiry_height: NEXT + 100,
        direction: 0,
        duration_blocks: 20,
        custody: GovernanceLockCustody {
            escrowed: true,
            asset_definition_id: stx.gov.voting_asset_id.clone(),
            bond_escrow_account: stx.gov.bond_escrow_account.clone(),
            slash_receiver_account: stx.gov.slash_receiver_account.clone(),
        },
    }
}

fn deployment(code: u8) -> ProposalKind {
    ProposalKind::DeployContract(DeployContractProposal {
        proposal_operator: account([0xE0; 32]),
        contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
            .parse()
            .expect("contract address"),
        code_hash: ContractCodeHash::new([code; 32]),
        abi_hash: ContractAbiHash::new([0x41; 32]),
        abi_version: AbiVersion::new(1),
        manifest_provenance: None,
    })
}

/// Write one attempt with its proposal, and return its ID.
fn put_attempt(
    stx: &mut StateTransaction<'_, '_>,
    code: u8,
    build: impl FnOnce(&ProposalKind, &NetworkId) -> ParliamentAttemptStateV1,
) -> GovernanceAttemptId {
    let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed([0x5a; Hash::LENGTH]),
    ));
    let proposal = deployment(code);
    let attempt = build(&proposal, &network);
    let id = attempt.attempt().id;
    stx.world.governance_proposals.insert(
        proposal.fingerprint(),
        GovernanceProposalRecord {
            proposer: account([0xE0; 32]),
            kind: proposal,
            created_height: 1,
            status: GovernanceProposalStatus::Proposed,
        },
    );
    stx.world
        .put_parliament_attempt(attempt)
        .expect("retain the fixture attempt");
    id
}

/// Whether [`NEXT`] accepts `UnregisterCitizen` from each account, or why it does not.
fn releases(state: &State, accounts: &[AccountId]) -> Vec<Result<(), String>> {
    let mut block = state.block(header(NEXT));
    accounts
        .iter()
        .map(|account| {
            // Each transaction is dropped, so every citizen asks first.
            let mut stx = block.transaction_for_fastpq_protocol_testing();
            let owner = account.clone();
            let error = match (UnregisterCitizen { owner }).execute(account, &mut stx) {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
            let mut text = error.to_string();
            let mut source = error.source();
            while let Some(cause) = source {
                text = format!("{text}: {cause}");
                source = cause.source();
            }
            Err(text)
        })
        .collect()
}

fn blockers(state: &State, account: &AccountId) -> Vec<CitizenshipBondBlockerV1> {
    citizenship_bond_blockers(&state.world.view(), account, NEXT).collect()
}

#[test]
fn a_bond_is_releasable_exactly_when_the_next_block_releases_it() {
    use CitizenshipBondBlockerV1 as Blocker;
    use iroha_data_model::governance::types::GovernanceAttemptStatusV1 as Status;

    let (anonymous, members) = anonymous_attempt();
    let citizens = citizens(members.into_iter());
    let having = |wanted: &[Attempt]| -> Vec<AccountId> {
        let some = citizens
            .iter()
            .filter(|citizen| wanted.contains(&citizen.attempt));
        some.map(|citizen| citizen.account.clone()).collect()
    };
    let state = ledger(&citizens);
    let anonymous_id = anonymous.attempt().id;
    let mut attempts = BTreeMap::new();
    commit_latest(&state, |stx| {
        for shared in [Referendum::Open, Referendum::Ending, Referendum::Closed] {
            put_referendum(stx, &format!("ballots-{shared:?}"), shared);
            let voters = citizens.iter().filter(|citizen| citizen.ballot == shared);
            let locks = voters
                .map(|voter| (voter.account.clone(), lock(stx, &voter.account)))
                .collect();
            stx.world.put_governance_locks(
                format!("ballots-{shared:?}"),
                GovernanceLocksForReferendum { locks },
            );
        }
        for (index, citizen) in citizens.iter().enumerate() {
            let account = &citizen.account;
            stx.world.citizens.insert(
                account.clone(),
                CitizenshipRecord::new(account.clone(), Quantity::from(BOND), 1),
            );
            if citizen.own != Referendum::None {
                let id = format!("own-{index}");
                put_referendum(stx, &id, citizen.own);
                stx.world
                    .citizen_referendum_proposers
                    .insert(account.clone(), id);
            }
        }
        let live = having(&[Attempt::Live, Attempt::LiveAndAnonymous]);
        let live = put_attempt(stx, 1, |proposal, network| {
            inviting_parliament_attempt_for_testing(proposal, live, network, 2, 20)
        });
        attempts.insert("live", live);
        for (name, code, kind, height) in [
            ("enacting", 2, Attempt::Enacting, NEXT),
            ("certified", 3, Attempt::Certified, NEXT + 1),
        ] {
            let members = having(&[kind]);
            let id = put_attempt(stx, code, |proposal, network| {
                certified_parliament_attempt_for_testing(proposal, members, network, height)
            });
            attempts.insert(name, id);
        }
    });
    put_anonymous_rows(&state, anonymous_id, Some(anonymous));

    let accounts: Vec<_> = citizens
        .iter()
        .map(|citizen| citizen.account.clone())
        .collect();
    let released = releases(&state, &accounts);
    let mut codes = IndexSet::new();
    for ((index, citizen), released) in citizens.iter().enumerate().zip(&released) {
        let shown = format!(
            "own {:?}, ballot {:?}, attempt {:?}",
            citizen.own, citizen.ballot, citizen.attempt
        );
        let mut expected = Vec::new();
        if citizen.own == Referendum::Open {
            expected.push(Blocker::OpenReferendumProposal(format!("own-{index}")));
        }
        if citizen.ballot == Referendum::Open {
            expected.push(Blocker::OpenReferendumBallot("ballots-Open".to_owned()));
        }
        match citizen.attempt {
            Attempt::Live | Attempt::LiveAndAnonymous => {
                expected.push(Blocker::ParliamentAttempt(attempts["live"]));
            }
            Attempt::Certified => {
                expected.push(Blocker::ParliamentAttempt(attempts["certified"]));
            }
            Attempt::None | Attempt::Enacting | Attempt::Anonymous => {}
        }
        if matches!(
            citizen.attempt,
            Attempt::Anonymous | Attempt::LiveAndAnonymous
        ) {
            expected.push(Blocker::AnonymousParliamentAttempt(anonymous_id));
        }
        let blockers = blockers(&state, &citizen.account);
        assert_eq!(blockers, expected, "{shown}");
        assert_eq!(
            blockers.is_empty(),
            released.is_ok(),
            "{shown}: {released:?}"
        );
        codes.extend(blockers.iter().map(core::mem::discriminant));
    }
    assert_eq!(codes.len(), 4, "every reason must occur");
    // The next block did end the attempt that no longer holds a bond.
    let block = state.block(header(NEXT));
    let status = |name: &str| {
        let attempt = block.world.parliament_attempts.get(&attempts[name]);
        attempt.expect("attempt").attempt().status
    };
    assert!(!matches!(
        status("enacting"),
        Status::Active | Status::Certified
    ));
    assert_eq!(status("certified"), Status::Certified);
}

#[test]
fn a_row_that_names_no_record_releases_nobody() {
    let one = |own, ballot| Citizen {
        account: account([7; 32]),
        own,
        ballot,
        attempt: Attempt::None,
    };
    let dangling_attempt = GovernanceAttemptId::new([0x5c; 32]);
    let seeds: [fn(&mut StateTransaction<'_, '_>, &AccountId); 4] = [
        |_, _| {},
        |_, _| {},
        |stx, account| {
            stx.world
                .citizen_referendum_proposers
                .insert(account.clone(), "gone".to_owned());
        },
        |stx, account| {
            let locks = BTreeMap::from([(account.clone(), lock(stx, account))]);
            stx.world
                .put_governance_locks("gone".to_owned(), GovernanceLocksForReferendum { locks });
        },
    ];
    let expected = [
        None,
        Some(CitizenshipBondBlockerV1::AnonymousParliamentAttempt(
            dangling_attempt,
        )),
        Some(CitizenshipBondBlockerV1::OpenReferendumProposal(
            "gone".to_owned(),
        )),
        Some(CitizenshipBondBlockerV1::OpenReferendumBallot(
            "gone".to_owned(),
        )),
    ];
    for (seed, expected) in seeds.into_iter().zip(expected) {
        let citizens = [one(Referendum::None, Referendum::None)];
        let owner = &citizens[0].account;
        let state = ledger(&citizens);
        commit_latest(&state, |stx| {
            let record = CitizenshipRecord::new(owner.clone(), Quantity::from(BOND), 1);
            stx.world.citizens.insert(owner.clone(), record);
            seed(stx, owner);
        });
        if let Some(CitizenshipBondBlockerV1::AnonymousParliamentAttempt(id)) = expected {
            put_anonymous_rows(&state, id, None);
        }
        let blockers = blockers(&state, owner);
        assert_eq!(blockers, expected.into_iter().collect::<Vec<_>>());
        let released = releases(&state, std::slice::from_ref(owner));
        assert_eq!(blockers.is_empty(), released[0].is_ok(), "{released:?}");
    }
}
