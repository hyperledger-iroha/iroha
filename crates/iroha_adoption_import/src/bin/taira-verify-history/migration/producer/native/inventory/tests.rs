//! Every case changes one text of one table of the pair in [`fixture`].
use super::{
    super::{convert, stakes},
    fixture::{Pair, new, new_load, old, old_load, pair, payout},
    old_stakes::{ELECTIONS, HOSTS, OldAsset, OldShare, OldStakes, OldValidator, decoded, stored},
    open_acts::written,
    stake_acts::{Actors, chosen, staked},
    *,
};
use iroha_adoption_import::{PredecessorDerivation, rekey_controller_id, retired_literal};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::protocol_domains,
    nexus::{PublicLaneStakeShare, PublicLaneValidatorStatus},
    nft::NftId,
    nft_market::NftCustodyPurposeV1,
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    smart_contract::ContractAddress,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::peer::PeerId;
use norito::{
    codec::{Decode, DecodeAll as _, Encode},
    json::{Map, Value},
};
use std::borrow::Cow;

#[path = "tests/offices.rs"]
mod offices;
#[path = "tests/open.rs"]
mod open;
#[path = "tests/work.rs"]
mod work;

fn run(pair: &Pair) -> Result<Rows, Refusal> {
    compare(&pair.source, &pair.target, &pair.required, &pair.npos)
}

fn refused(pair: &Pair) -> Option<(u32, &'static str)> {
    let refusal = run(pair).err()?;
    Some((refusal.code, refusal.table))
}

/// One table of a State, as text.
fn table_of(state: &str, name: &str) -> String {
    let members = parts(state).unwrap();
    let world = parts(&members["world"]).unwrap();
    let table = world.get(name).or_else(|| members.get(name)).unwrap();
    table.to_string()
}

fn set(state: &mut String, name: &str, table: &str) {
    let before = table_of(state, name);
    assert_ne!(before, table, "{name}");
    assert_eq!(state.matches(&before).count(), 1, "{name}");
    *state = state.replace(&before, table);
}

/// Change one text of a table, which must occur there exactly once.
fn swap(state: &mut String, name: &str, from: &str, to: &str) {
    let table = table_of(state, name);
    assert_eq!(table.matches(from).count(), 1, "{name}: {from}");
    set(state, name, &table.replace(from, to));
}

/// Change the value of the first row of a stake table.
fn change<V: Decode + Encode>(state: &mut String, name: &str, change: impl FnOnce(&mut V)) {
    let table = table_of(state, name);
    let mut texts = table.split(r#""encoded_hex":""#).skip(2);
    let text = texts.next().unwrap().split('"').next().unwrap();
    let mut row = V::decode_all(&mut hex::decode(text).unwrap().as_slice()).unwrap();
    change(&mut row);
    let value = |text: &str| format!(r#""value":{{"encoded_hex":"{text}"}}"#);
    let changed = table.replacen(&value(text), &value(&hex::encode(row.encode())), 1);
    set(state, name, &changed);
}

#[test]
fn a_converted_state_is_accepted_and_its_rows_are_counted() {
    let rows = run(&pair()).unwrap();
    assert_eq!(rows.compared.accounts, 7);
    assert_eq!(rows.compared.protocol_accounts, 1);
    assert_eq!(rows.compared.multisig_accounts, 1);
    assert_eq!(
        rows.lines,
        [
            "Compared accounts: 7, 1 of them multisig and 1 without a key. ID histories: 1. Aliases: 1.",
            "Compared balances: 3. The balances of each of the 1 assets add up to its supply.",
            "Compared permissions: 3 of 2 accounts. Roles: 2. Members of roles: 2.",
            "Compared stakes: 8 shares, 8 validators, 9 escrow rows. Paid back: returned_stakes=0 withdrawals=0 removed_validators=0 returned_sum=0.",
            "Compared offline money: 1 rows of the ledger, by sums. Payers of loads: 0.",
            "Compared owners of domains: 1. Citizens and their bonds: 1.",
            "Compared rows that any account can leave behind: 0, and 0 in the list of the archive. Escrows that hold less than they owe: 0.",
            "Compared rows in the storage of contracts: 0. Unchanged, because no rule can convert them: 0.",
            "Compared rows of the network in the same storage: 0, among them 0 names and 0 claims of the faucet.",
            "Compared storage providers: 0, with 0 signers, 0 capacities, 0 pins and 0 orders.",
            "Compared programs of sponsors: 0, with 0 revisions, 0 vaults, 0 enrollments and 0 counters.",
            "Compared rules of guardians: 0, and open requests: 0. Sequence numbers of accounts: 0. Balances with metadata: 0.",
            "Compared triggers: 0. Programs with a manifest: 0, and 0 of them got another program from the author.",
        ]
    );
}

/// If any account changes its key in A, the old release leaves an undo row for each validator, also
/// where nothing changed. Such a row is no change. Every other undo row of the four stake tables
/// is one, because the converted State has none.
#[test]
fn only_an_undo_row_that_equals_its_present_row_is_no_change_of_the_stakes() {
    let plain = run(&pair()).unwrap();
    let undone = |name: &str, row: &str| {
        let mut pair = pair();
        let undo = format!(r#""revert":[{row}]"#);
        swap(&mut pair.source, name, r#""revert":[]"#, &undo);
        run(&pair).map_err(|refusal| (refusal.code, refusal.table))
    };
    let first = |name: &str| {
        let table = table_of(&pair().source, name);
        let rows = parts(&table).unwrap()["blocks"].to_string();
        rows[1..rows.find("}}").unwrap() + 2].to_owned()
    };
    for (name, differs) in [
        (VALIDATORS, SHARES),
        (SHARES, VALIDATORS),
        (CUSTODY, CUSTODY),
        (RESERVES, RESERVES),
    ] {
        let row = first(name);
        let rows = undone(name, &row).unwrap();
        assert_eq!(rows.lines, plain.lines, "{name}");
        assert_eq!(rows.money, plain.money, "{name}");
        // The row was not there before A.
        let (key, _) = row.split_once(r#","value""#).unwrap();
        let absent = undone(name, &format!(r#"{key},"value":null}}"#));
        assert_eq!(absent.err(), Some((STAKES, differs)), "{name}");
    }

    // Another peer had the seat before A. No sum shows it.
    let row = first(VALIDATORS);
    let value = row.rsplit('"').nth(1).unwrap();
    let mut record: OldValidator = decoded(&hex::decode(value).unwrap()).unwrap();
    let peer = KeyPair::from_seed(vec![78; 32], Algorithm::BlsNormal);
    record.peer_id = PeerId::new(peer.public_key().clone());
    let other = undone(
        VALIDATORS,
        &row.replace(value, &hex::encode(record.encode())),
    );
    assert_eq!(other.err(), Some((STAKES, VALIDATORS)));
}

/// One change in the converted State. Each group of rows has its own code.
#[test]
fn one_changed_row_of_the_converted_state_is_refused() {
    let edits: [(&str, String, String, u32); 12] = [
        ("assets", r#":"7""#.into(), r#":"8""#.into(), 1745),
        ("account_controllers", new(1), new(8), 1744),
        // Two permissions, the second one in the undo rows as well.
        (
            PERMISSIONS,
            "CanMintAssetToAccount".into(),
            "CanMintAssetToAccounts".into(),
            AUTHORITY,
        ),
        (
            PERMISSIONS,
            r#"{"value":[{"name":"CanBurnAsset""#.into(),
            r#"{"value":[{"name":"CanBurnAssets""#.into(),
            AUTHORITY,
        ),
        // The account of a permission.
        (PERMISSIONS, new(8), new(6), AUTHORITY),
        (ROLES, new(5), new(6), AUTHORITY),
        (MEMBERS, "|auditor".into(), "|auditors".into(), AUTHORITY),
        (
            MEMBERS,
            format!("{}|auditor", new(1)),
            format!("{}|auditor", new(2)),
            AUTHORITY,
        ),
        // A role that A gave, as if the account had it before.
        (
            MEMBERS,
            r#"":null},"blocks""#.into(),
            r#"":{"value":null}},"blocks""#.into(),
            AUTHORITY,
        ),
        // The owner of a domain, now and before A.
        (DOMAINS, new(1), new(6), AUTHORITY),
        (DOMAINS, new(5), new(6), AUTHORITY),
        (CITIZENS, "1000000".into(), "1000001".into(), AUTHORITY),
    ];
    for (name, from, to, code) in edits {
        let mut pair = pair();
        swap(&mut pair.target, name, &from, &to);
        assert_eq!(refused(&pair), Some((code, name)), "{from}");
    }

    let mut pair = pair();
    set(&mut pair.target, OFFLINE, &payout(13));
    assert_eq!(refused(&pair), Some((1756, OFFLINE)));
}

/// The same check with a change in the old State: the two files do not belong together.
#[test]
fn one_changed_row_of_the_old_state_is_refused() {
    for (name, from, to, code) in [
        ("assets", r#":"7""#, r#":"8""#, 1745),
        (PERMISSIONS, "CanMintAssetToAccount", "CanMint", AUTHORITY),
        (MEMBERS, "|auditor", "|auditors", AUTHORITY),
    ] {
        let mut pair = pair();
        swap(&mut pair.source, name, from, to);
        assert_eq!(refused(&pair), Some((code, name)));
    }
}

/// `reconcile_genesis_stakes` needs the first liable height of every stake. If the conversion
/// moved it, a seat could leave without an answer for what it signed before.
#[test]
fn a_changed_stake_is_refused() {
    type Edit = fn(&mut PublicLaneStakeShare);
    let edits: [Edit; 3] = [
        |share| {
            let principal = share.lots.remove(&1).unwrap();
            share.lots.insert(2, principal);
        },
        |share| {
            share.bonded = Quantity::from(8u32);
            share.lots.insert(1, Quantity::from(8u32));
        },
        |share| {
            share.metadata.insert("note".parse().unwrap(), 1u32);
        },
    ];
    for edit in edits {
        let mut pair = pair();
        change(&mut pair.target, SHARES, edit);
        assert_eq!(refused(&pair), Some((STAKES, SHARES)));
    }

    let mut other = pair();
    change(
        &mut other.target,
        VALIDATORS,
        |row: &mut PublicLaneValidatorRecord| row.status = PublicLaneValidatorStatus::Exited,
    );
    assert_eq!(refused(&other), Some((STAKES, VALIDATORS)));

    let mut other = pair();
    change(
        &mut other.target,
        CUSTODY,
        |row: &mut (AssetId, Quantity)| {
            row.1 = Quantity::from(8u32);
        },
    );
    assert_eq!(refused(&other), Some((STAKES, CUSTODY)));

    let mut other = pair();
    change(&mut other.target, RESERVES, |row: &mut Quantity| {
        *row = Quantity::from(57u32);
    });
    assert_eq!(refused(&other), Some((STAKES, RESERVES)));

    // Another seat than the archive names.
    let mut other = pair();
    let (seat, _) = other.required.live.pop_first().unwrap();
    other.required.historical.remove(&seat);
    assert_eq!(refused(&other), Some((STAKES, SHARES)));
}

/// Account 1 bonds 3 with a validator of the genesis and asks for 1 of it back. Account 5
/// registers as a validator with a stake of 1. The cut pays all of it back, so the converted
/// State is the one without these acts.
fn acted(last_block: bool) -> Pair {
    let mut pair = pair();
    let actors = Actors {
        staker: old(1),
        late: old(5),
    };
    pair.source = staked(&pair.source, &actors, last_block);
    pair
}

#[test]
fn stakes_of_others_go_back_and_a_late_validator_leaves() {
    let (rows, plain) = (run(&acted(false)).unwrap(), run(&pair()).unwrap());
    assert_eq!(
        rows.returned,
        "returned_stakes=2 withdrawals=1 removed_validators=1 returned_sum=4"
    );
    assert_eq!(rows.money, plain.money);
    assert_eq!(rows.obligations, plain.obligations);

    // One unit of the payment stays on the escrow account. The supply is still right.
    let mut short = acted(false);
    swap(&mut short.target, "assets", r#":"7""#, r#":"6""#);
    swap(&mut short.target, "assets", r#":"56""#, r#":"57""#);
    assert_eq!(refused(&short), Some((1745, "assets")));

    // The validator without an office is still registered as a peer or with its key.
    for name in ["peers", "consensus_keys", "consensus_keys_by_pk"] {
        let mut kept = acted(false);
        let table = table_of(&kept.source, name);
        set(&mut kept.target, name, &table);
        assert_eq!(refused(&kept), Some((STAKES, name)));
    }
}

/// The State of [`acted`] and its converted State, after the late validator was chosen for epoch 8.
fn elected() -> Pair {
    let mut pair = acted(false);
    pair.source = chosen(&pair.source, &old(5), false, false);
    pair.target = chosen(&pair.target, &old(5), false, true);
    pair
}

/// A committee without a decision ends with the validator that it names. Its row is in the list
/// and also in the converted State. The offer of the validator is only in the list.
#[test]
fn a_chosen_committee_and_an_offer_end_with_their_validator() {
    let tables = |pair: &Pair| -> Vec<&'static str> {
        let rows = run(pair).unwrap();
        assert!(
            rows.archived
                .iter()
                .all(|row| row.kept == (row.table == ELECTIONS) && row.contract.is_empty())
        );
        rows.archived.iter().map(|row| row.table).collect()
    };
    assert_eq!(tables(&elected()), [HOSTS, ELECTIONS]);

    // The network cancelled it before the cut. This is history, and nothing ends.
    let outcome = |kind| format!(r#""outcome":{{"decision":{{"kind":"{kind}"}}}}"#);
    let mut decided = elected();
    for state in [&mut decided.source, &mut decided.target] {
        let cancelled = outcome("retain_and_cancel");
        swap(state, ELECTIONS, r#""outcome":null"#, &cancelled);
    }
    assert_eq!(tables(&decided), [HOSTS]);
    // The committee took office with the validator that the cut would remove.
    for state in [&mut decided.source, &mut decided.target] {
        swap(state, ELECTIONS, "retain_and_cancel", "activate");
    }
    assert_eq!(refused(&decided), Some((STAKES, ELECTIONS)));

    // The converter decided itself, or it changed the row.
    for (from, to) in [
        (r#""outcome":null"#, outcome("retain_and_cancel").as_str()),
        ("28801", "25201"),
        (r#""8":"#, r#""9":"#),
        (r#""pq_readiness":[]"#, r#""pq_readiness":[1]"#),
        (r#""committee":[{"validator""#, r#""committee":[{"nobody""#),
    ] {
        let mut changed = elected();
        swap(&mut changed.target, ELECTIONS, from, to);
        assert_eq!(refused(&changed), Some((STAKES, ELECTIONS)), "{to}");
    }
    for name in [ELECTIONS, HOSTS] {
        // The converted State lost the committee, or it kept the offer.
        let mut other = elected();
        let table = table_of(&other.source, name);
        let empty = table_of(&pair().source, name);
        let state = if name == HOSTS { &table } else { &empty };
        let found = table_of(&other.target, name);
        let mut world = table_of(&other.target, "world");
        let member = |table: &str| format!(r#""{name}":{table}"#);
        world = world.replace(&member(&found), &member(state));
        set(&mut other.target, "world", &world);
        assert_eq!(refused(&other), Some((STAKES, name)));
    }
}

/// If the last block made the stakes, the escrow and one owner had another balance before it.
/// The converted State needs their former balances as undo rows, although both images agree.
#[test]
fn stakes_of_the_last_block_leave_undo_rows_of_the_balances() {
    let mut pair = acted(true);
    assert_eq!(refused(&pair), Some((1745, "assets")));
    let coin = sccp_taira_xor_asset_definition_id();
    let undo = [(5, "4.5"), (9, "56")]
        .map(|(n, amount)| format!(r#""{coin}#{}":{{"value":"{amount}"}},"#, new(n)))
        .concat();
    let (from, to) = (r#"{"revert":{"#, format!(r#"{{"revert":{{{undo}"#));
    swap(&mut pair.target, "assets", from, &to);
    assert_eq!(refused(&pair), None);
}

/// A changed registry of peers is refused also if no validator leaves.
#[test]
fn another_registry_of_peers_is_refused() {
    for (name, from, to) in [
        ("peers", r#"{"revert":null"#, r#"{"revert":{"value":[]}"#),
        ("consensus_keys", "Validator:seat-1", "Validator:seat-9"),
        (
            "consensus_keys_by_pk",
            r#""name":"seat-1""#,
            r#""name":"seat-9""#,
        ),
    ] {
        let mut pair = pair();
        swap(&mut pair.target, name, from, to);
        assert_eq!(refused(&pair), Some((STAKES, name)));
    }
}

/// The step of the conversion refuses these too. The reader must not hide them, because it
/// computes the totals itself.
#[test]
fn stake_tables_of_the_old_state_that_do_not_add_up_are_refused() {
    let one = || Quantity::from(1u32);
    let mut pairs = [0; 4].map(|_| pair());
    let [validator, share, custody, reserve] = &mut pairs;
    let more = |sum: &mut Quantity| *sum = sum.checked_add(&one()).unwrap();
    change(
        &mut validator.source,
        VALIDATORS,
        |row: &mut OldValidator| {
            more(&mut row.total_stake);
        },
    );
    // A validator of the genesis with a note at its own stake.
    change(&mut share.source, SHARES, |row: &mut OldShare| {
        row.metadata.insert("note".parse().unwrap(), 1u32);
    });
    change(
        &mut custody.source,
        CUSTODY,
        |row: &mut (OldAsset, Quantity)| {
            more(&mut row.1);
        },
    );
    change(&mut reserve.source, RESERVES, more);
    for (pair, table) in pairs.iter().zip([VALIDATORS, SHARES, CUSTODY, RESERVES]) {
        assert_eq!(refused(pair), Some((STAKES, table)));
    }
}

/// Two programs compute the result of the payments, and only this test calls both. The converted
/// tables of the stakes are again those of the genesis.
#[test]
fn the_reader_and_the_step_of_the_conversion_agree() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let value = |text: &str| json::from_str::<Value>(text).unwrap();
    let genesis = pair().source;
    let genesis = parts(&genesis).unwrap();
    let parameters = format!(
        concat!(
            r#"{{"revert":null,"blocks":{{"custom":{{"sumeragi_npos_parameters":"#,
            r#"{{"id":"sumeragi_npos_parameters","payload":{{"xor_asset_definition_id":"{}"}}}}}}}}}}"#
        ),
        sccp_taira_xor_asset_definition_id()
    );
    for last_block in [false, true] {
        let source = chosen(&acted(last_block).source, &old(5), last_block, false);
        let mut state = parts(&source).unwrap();
        let world = state.remove("world").unwrap();
        let mut world = parts(&world).unwrap();
        world.insert("parameters", Cow::Borrowed(&parameters));
        // The step looks for a validator in office in these tables. Nobody has one here.
        for name in ["commit_topology", "prev_commit_topology"] {
            state.insert(name, Cow::Borrowed(EMPTY));
        }
        for name in OFFICES {
            world.entry(name).or_insert(Cow::Borrowed(EMPTY));
        }

        let reader = OldStakes::read(&state).unwrap();
        let old = world.clone();
        let settled = stakes::settle(&mut state, &mut world, 2).unwrap();
        let lines = settled.lines();
        assert!(
            lines
                .last()
                .unwrap()
                .starts_with(&reader.summary().unwrap())
        );
        let balances = reader.balances(&old).unwrap().unwrap();
        assert_eq!(value(&world["assets"]), value(&balances));
        assert_eq!(reader.peers(&old, &world), Ok(()));
        // The one list for the archive has these rows. The pair has no other one.
        let list = reconstruct::archived::collect(&reconstruct::archived::Old {
            state: &state,
            world: &world,
            addresses: &reconstruct::source_accounts(&world).unwrap().addresses,
            height: 2,
            settled: &settled,
        });
        assert_eq!(list.unwrap(), settled.archived());
        // The step leaves the row of the committee as it is. Another one adds the empty list.
        let kept = chosen(&pair().target, &self::old(5), last_block, true);
        let kept = table_of(&kept, ELECTIONS);
        assert_eq!(world[ELECTIONS], old[ELECTIONS]);
        world.insert(ELECTIONS, Cow::Owned(kept));
        let ended = settled.archived().iter();
        let ended: BTreeSet<ArchivedRow> = ended.map(convert::place).collect();
        assert_eq!(ended.len(), if last_block { 3 } else { 2 });
        assert_eq!(reader.ended(&old, &world), Ok(ended));
        for name in [VALIDATORS, SHARES, CUSTODY, RESERVES] {
            assert_eq!(stored(&state, name), stored(&genesis, name), "{name}");
        }
    }
}

const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
const OFFICES: [&str; 15] = [
    "consensus_schedule",
    "sumeragi_lanes",
    "consensus_evidence",
    "global_beacon_key_sessions",
    "global_beacon_dkg",
    "tle_key_sessions",
    "tle_key_session_rosters",
    "timed_ovn_evidence",
    "domain_committees",
    "soracloud_inrou_host_capabilities",
    "soracloud_inrou_replica_runtime",
    "soracloud_inrou_service_placements",
    "soracloud_hf_shared_lease_members",
    "soracloud_hf_shared_lease_pools",
    "validator_committee_transitions",
];

/// A program that writes both files could copy one of them.
#[test]
fn a_copy_of_the_old_state_or_of_one_of_its_tables_is_refused() {
    let mut copied = pair();
    copied.target.clone_from(&copied.source);
    assert_eq!(refused(&copied), Some((1743, "accounts")));

    for name in [
        PERMISSIONS,
        ROLES,
        MEMBERS,
        DOMAINS,
        CITIZENS,
        VALIDATORS,
        SHARES,
        CUSTODY,
        RESERVES,
    ] {
        let mut copied = pair();
        let table = table_of(&copied.source, name);
        set(&mut copied.target, name, &table);
        let (_, refused) = refused(&copied).unwrap();
        assert_eq!(refused, name);
    }
}

/// The old release does not check this sum when it opens a State. If it is wrong in both
/// States, every row still agrees.
#[test]
fn a_supply_that_nobody_holds_is_refused_also_if_both_states_have_it() {
    for (name, from, to, table) in [
        ("asset_definitions", "67.5", "67.6", "asset_definitions"),
        ("assets", r#":"4.5""#, r#":"4.4""#, "asset_definitions"),
    ] {
        let mut pair = pair();
        swap(&mut pair.source, name, from, to);
        swap(&mut pair.target, name, from, to);
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let [source, target] = [&pair.source, &pair.target].map(|state| parts(state).unwrap());
        let [source, target] = [&source, &target].map(|state| world(state).unwrap());
        let addresses = reconstruct::source_accounts(&source).unwrap().addresses;
        assert!(reconstruct::verify_balances(&source, &target, &addresses).is_ok());
        assert_eq!(refused(&pair), Some((SUPPLY, table)));
    }
}

/// The converter keeps a permission that it does not know. If its payload names an account, the
/// old address would stay in the new State and nobody could use the permission.
#[test]
fn an_account_in_an_unknown_permission_is_refused_if_the_converter_left_it() {
    let known = "CanMintAssetToAccount";
    let mut pair = pair();
    swap(&mut pair.source, PERMISSIONS, known, "CanWave");
    swap(&mut pair.target, PERMISSIONS, known, "CanWave");
    assert_eq!(refused(&pair), None);

    swap(&mut pair.target, PERMISSIONS, &new(8), &old(8));
    assert_eq!(refused(&pair), Some((AUTHORITY, PERMISSIONS)));
}

/// A name that an application chose may look like an address. It stays, so nobody can stop the
/// cut with such a name.
#[test]
fn a_chosen_name_that_looks_like_an_address_stays() {
    let mut pair = pair();
    assert!(table_of(&pair.target, PERMISSIONS).contains(&old(1)));
    assert!(table_of(&pair.target, ROLES).contains(&old(1)));
    assert_eq!(refused(&pair), None);
    swap(&mut pair.target, PERMISSIONS, &old(1), &new(1));
    assert_eq!(refused(&pair), Some((AUTHORITY, PERMISSIONS)));
}

/// The sums of two ledgers agree also if a load names somebody else.
#[test]
fn another_payer_or_beneficiary_of_a_load_is_refused() {
    // Nobody registered account 8. An account can be gone since it paid.
    let with = |target: String| {
        let mut pair = pair();
        set(&mut pair.source, OFFLINE, &old_load(8, 5));
        set(&mut pair.target, OFFLINE, &target);
        pair
    };
    let rows = run(&with(new_load(8, 5))).unwrap();
    assert!(rows.lines[4].ends_with(" Payers of loads: 1."));
    for (payer, beneficiary) in [(1, 5), (8, 6)] {
        let pair = with(new_load(payer, beneficiary));
        assert_eq!(refused(&pair), Some((LOADS, OFFLINE)));
    }
}

type Texts = BTreeMap<String, String>;

/// The tables of the old World of the pair, with another text for one of them, and its accounts
/// with their new IDs.
fn old_world(changed: Option<(&str, String)>) -> (Texts, Texts) {
    let pair = pair();
    let state = parts(&pair.source).unwrap();
    let texts = world(&state).unwrap().into_iter();
    let mut tables: Texts = texts
        .map(|(name, text)| (name.to_owned(), text.into_owned()))
        .collect();
    let accounts = reconstruct::source_accounts(&view(&tables)).unwrap();
    if let Some((name, text)) = changed {
        tables.insert(name.to_owned(), text).unwrap();
    }
    (tables, accounts.addresses)
}

fn view(tables: &Texts) -> Parts<'_> {
    tables
        .iter()
        .map(|(name, text)| (name.as_str(), Cow::Borrowed(text.as_str())))
        .collect()
}

/// The converter gives the set of accounts and an ID for each. A wrong ID must not pass because
/// both readers take it over.
#[test]
fn another_id_for_an_account_is_refused() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (tables, accounts) = old_world(None);
    assert!(source::Names::new(&view(&tables), &accounts).is_ok());
    let foreign = AccountId::protocol(protocol_domains::BOND_VAULT, &[b"another"]).to_string();
    // Account 9 belongs to the network. The others belong to a key.
    for (account, wrong) in [
        (9, foreign.clone()),
        (9, new(1)),
        (1, foreign),
        (1, new(9)),
        (5, new(1)),
    ] {
        let mut accounts = accounts.clone();
        assert_ne!(accounts.insert(old(account), wrong.clone()), Some(wrong));
        let refusal = source::Names::new(&view(&tables), &accounts).err().unwrap();
        assert_eq!((refusal.code, refusal.table), (IDENTITIES, "accounts"));
    }
    // The State has no gas account of this genesis.
    let mut accounts = accounts;
    accounts.remove(&old(9)).unwrap();
    assert!(network_accounts::derive(&view(&tables), &accounts).is_err());
}

/// The number and the digest come from another program: `derive_non_signing_ed25519_key`,
/// `retired_single_id` and `commitment.protocol_id` of `scripts/account_rekey_vectors.py`. It
/// also gave the ID of all 18 accounts of the network in the State at 22,508.
#[test]
fn the_fixed_accounts_of_the_network_agree_with_the_python_rule() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (tables, accounts) = old_world(None);
    let fixed = network_accounts::derive(&view(&tables), &accounts).unwrap();
    let lines: Vec<_> = fixed
        .iter()
        .map(|(old, new)| format!("{old}\t{new}\n"))
        .collect();
    // Three profiles with eight accounts, four routes, one for atomic exchange, one for gas.
    assert_eq!(lines.len(), 30);
    assert_eq!(
        hex::encode(Sha256::digest(lines.concat())),
        "62533d72c8542a4644938f07bf05583dfb8ad1d77744f3a3c97567b0c7aa26db"
    );
}

/// The escrow of a role that nobody registered. The rule for keys would give it the ID of an
/// ordinary account, and both programs could make that mistake.
#[test]
fn an_unregistered_account_of_the_network_keeps_its_kind() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let fields = [b"sora-nexus-v1".as_slice(), b"gov.bond_escrow_account"];
    let domain = protocol_domains::PROFILE_KEYLESS_ROLE;
    let retired = PredecessorDerivation::NonSigningKey(fields.map(<[u8]>::to_vec).to_vec());
    let retired = retired.retired_id(domain);
    let before = retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap();
    let own = AccountId::protocol(domain, &fields).to_string();
    let ordinary = AccountId::from_id_bytes(rekey_controller_id(&retired).unwrap()).to_string();

    let mut pair = pair();
    swap(&mut pair.source, PERMISSIONS, &old(8), &before);
    swap(&mut pair.target, PERMISSIONS, &new(8), &own);
    assert_eq!(refused(&pair), None);
    swap(&mut pair.target, PERMISSIONS, &own, &ordinary);
    assert_eq!(refused(&pair), Some((AUTHORITY, PERMISSIONS)));
}

/// A contract, an escrow, a lease, a bond, a game and a held token own an account without a key.
/// Its ID follows from the row, now and in the undo rows.
#[test]
fn the_accounts_of_contracts_and_open_rows_follow_from_the_old_state() {
    const CONTRACTS: &str = "contract_subject_bindings";
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let literal = |retired: Vec<u8>| retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap();
    let hash = Hash::new(b"row");
    let coin = sccp_taira_xor_asset_definition_id();
    let nft: NftId = "car$branch.bank".parse().unwrap();
    let purpose = NftCustodyPurposeV1::GameWager;
    let network = TAIRA_NETWORK_ID_V1.to_vec();
    let id = <[u8; Hash::LENGTH]>::from(hash).to_vec();
    let asset = coin.to_string().into_bytes();
    let placed = vec![network.clone(), id.clone(), asset.clone()];
    let held = vec![network.clone(), id, purpose.encode(), nft.encode()];
    let leased = vec![network, vec![7; 32], asset];
    for (table, member, domain, key, fields) in [
        (
            "asset_escrows",
            "custody",
            protocol_domains::ESCROW_CUSTODY,
            written(&hash),
            placed.clone(),
        ),
        (
            "vpn_leases",
            "custody_account_id",
            protocol_domains::VPN_LEASE_CUSTODY,
            written(&[7_u8; 32]),
            leased,
        ),
        (
            "bonds",
            "vault",
            protocol_domains::BOND_VAULT,
            written(&coin),
            vec![coin.aid_bytes().to_vec()],
        ),
        (
            "game_sessions",
            "custody",
            protocol_domains::GAME_CUSTODY,
            written(&hash),
            placed,
        ),
        (
            "nft_custody_records",
            "custody",
            protocol_domains::NFT_CUSTODY,
            "any".to_owned(),
            held,
        ),
    ] {
        let account =
            literal(PredecessorDerivation::NonSigningKey(fields.clone()).retired_id(domain));
        let fields: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();
        let expected = AccountId::protocol(domain, &fields).to_string();
        // Every table reads only its own members.
        let row = Map::from([
            (member.to_owned(), Value::from(account.clone())),
            (
                "asset_definition".to_owned(),
                json::to_value(&coin).unwrap(),
            ),
            (
                "network_id".to_owned(),
                Value::from(written(&Hash::prehashed(TAIRA_NETWORK_ID_V1))),
            ),
            ("reservation_id".to_owned(), json::to_value(&hash).unwrap()),
            ("purpose".to_owned(), json::to_value(&purpose).unwrap()),
            ("nft_id".to_owned(), json::to_value(&nft).unwrap()),
        ]);
        let row = json::to_json(&Value::Object(row)).unwrap();
        for text in [
            format!(r#"{{"revert":{{}},"blocks":{{"{key}":{row}}}}}"#),
            format!(r#"{{"revert":{{"{key}":{{"value":{row}}}}},"blocks":{{}}}}"#),
        ] {
            let (tables, accounts) = old_world(Some((table, text)));
            let network = network_accounts::derive(&view(&tables), &accounts).unwrap();
            assert_eq!(network.get(&account), Some(&expected), "{table}");
        }
    }

    let text = "irohac1qyqqqqqqqqqqqqzdxunrxtm4v9a3nf9lfu7vy4w4y4rwlhcqard2w";
    let contract: ContractAddress = text.parse().unwrap();
    let subject = PredecessorDerivation::ContractSubject(contract.clone());
    let subject = literal(subject.retired_id(protocol_domains::CONTRACT_SUBJECT));
    let bound = |account: &str| {
        let row = format!(r#"{{"revert":{{}},"blocks":{{"{text}":{{"subject":"{account}"}}}}}}"#);
        let (tables, accounts) = old_world(Some((CONTRACTS, row)));
        network_accounts::derive(&view(&tables), &accounts)
    };
    let found = bound(&subject).unwrap();
    assert_eq!(found[&subject], contract.subject_id().to_string());
    assert_eq!(bound(&old(1)).unwrap_err(), Refusal::form(CONTRACTS));
}

#[test]
fn a_thread_of_another_network_gets_the_same_digests() {
    let pair = pair();
    let found = [TAIRA_DISCRIMINANT, 753].map(|network| {
        let _thread = ChainDiscriminantGuard::enter(network);
        run(&pair).unwrap()
    });
    assert_eq!(found[0], found[1]);
}

/// The two digests again, from the description of their form alone.
#[test]
fn the_digests_cover_exactly_the_named_tables() {
    fn field(bytes: &mut Vec<u8>, text: &[u8]) {
        bytes.extend((text.len() as u64).to_be_bytes());
        bytes.extend(text);
    }
    fn listed(state: &str, domain: &[u8], tables: &[&str]) -> Vec<u8> {
        let mut bytes = domain.to_vec();
        for name in tables {
            let table: Value = json::from_str(&table_of(state, name)).unwrap();
            let rows: Vec<(Vec<u8>, Vec<u8>)> = match table.get("blocks").unwrap() {
                // The fixture writes its rows in the order of their keys.
                Value::Object(rows) => rows
                    .iter()
                    .map(|(key, row)| {
                        let row = json::to_json(row).unwrap();
                        (key.clone().into_bytes(), row.into_bytes())
                    })
                    .collect(),
                Value::Array(rows) => rows
                    .iter()
                    .map(|row| {
                        let [key, value] = ["key", "value"].map(|name| {
                            let text = row.get(name).and_then(|blob| blob.get("encoded_hex"));
                            hex::decode(text.and_then(Value::as_str).unwrap()).unwrap()
                        });
                        (key, value)
                    })
                    .collect(),
                _ => panic!("{name} has rows"),
            };
            field(&mut bytes, name.as_bytes());
            bytes.extend((rows.len() as u64).to_be_bytes());
            for (key, value) in rows {
                field(&mut bytes, &key);
                field(&mut bytes, &value);
            }
        }
        bytes
    }

    let pair = pair();
    let rows = run(&pair).unwrap();
    let money = listed(
        &pair.target,
        b"iroha:taira:state-money:v1\0",
        &[
            "accounts",
            "account_controllers",
            "account_aliases",
            "asset_definitions",
            "assets",
        ],
    );
    assert_eq!(rows.money, <[u8; 32]>::from(Sha256::digest(money)));
    let mut obligations = listed(
        &pair.target,
        b"iroha:taira:state-obligations:v1\0",
        &[
            "account_permissions",
            "roles",
            "account_roles",
            "public_lane_validators",
            "public_lane_stake_shares",
            "public_lane_stake_custody",
            "public_lane_stake_reserves",
            "kagemusha_wallet_ledger",
        ],
    );
    obligations.extend(Sha256::digest(&pair.npos));
    assert_eq!(
        rows.obligations,
        <[u8; 32]>::from(Sha256::digest(obligations))
    );
}

#[test]
fn a_refusal_names_its_code_and_its_table() {
    let mut pair = pair();
    set(&mut pair.target, MEMBERS, "[]");
    assert_eq!(
        run(&pair).unwrap_err().to_string(),
        "state_comparison_refused=1761: account_roles"
    );
    pair.target = "{}".to_owned();
    assert_eq!(refused(&pair), Some((FORM, "the World")));
}
