//! A small old network: two validators of the genesis on two lanes, and accounts with money.
//!
//! A case lets the accounts act as in the old release and writes the State before and after the
//! last block. The expected result needs no second calculation: when every stake of others is
//! paid back, each account has the money of the genesis again, and the stake tables are those of
//! the genesis.

use super::{
    super::{OldWithdrawal, derive},
    *,
};
use iroha_crypto::{Algorithm, Hash, KeyPair, PublicKey};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard, protocol_domains::LOCALNET_GAS_CUSTODY},
    asset::AssetDefinitionId,
};

/// The genesis validators and their lanes. Each stake is 7.
const SEATS: [(u32, u8); 4] = [(0, 1), (0, 2), (5, 1), (5, 2)];
const STAKE: u32 = 7;
/// The account that holds every stake. It has 3.5 of its own.
const BANK: u8 = 9;
/// The money of each account before the genesis validators stake.
const MONEY: [(u8, &str); 8] = [
    (1, "20"),
    (2, "20"),
    (3, "5"),
    (4, "5"),
    (6, "100"),
    (7, "100"),
    (8, "0.25"),
    (BANK, "3.5"),
];
const HEIGHT: u64 = 12;
/// A validator that registers before block 25,200 is active from here on. It is the first block of
/// epoch 8.
const LATER: u64 = 28_801;

fn key(seed: u8, algorithm: Algorithm) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], algorithm)
        .public_key()
        .clone()
}

fn who(seed: u8) -> AccountController {
    AccountController::single(key(seed, Algorithm::Ed25519))
}

fn name(seed: u8) -> String {
    address(&who(seed)).unwrap()
}

fn peer(seed: u8) -> PeerId {
    PeerId::new(key(seed, Algorithm::BlsNormal))
}

fn definition() -> AssetDefinitionId {
    let mut uuid = [3; 16];
    uuid[6] = 0x43;
    uuid[8] = 0x83;
    AssetDefinitionId::from_uuid_bytes(uuid).unwrap()
}

fn escrow() -> OldAsset {
    OldAsset {
        account: who(BANK),
        definition: definition(),
        scope: AssetBalanceScope::Global,
    }
}

fn seat(lane: u32, validator: u8) -> Vec<u8> {
    (LaneId::new(lane), who(validator)).encode()
}

fn share(lane: u32, validator: u8, staker: u8) -> Vec<u8> {
    (LaneId::new(lane), who(validator), who(staker)).encode()
}

fn grow(sum: &mut Quantity, amount: &Quantity) {
    *sum = sum.checked_add(amount).unwrap();
}

fn shrink(sum: &mut Quantity, amount: &Quantity) {
    *sum = sum.checked_sub(amount).unwrap();
}

/// The tables that the acts below change.
#[derive(Clone)]
struct Chain {
    validators: Rows<Registration>,
    shares: Rows<OldShare>,
    custody: Rows<(OldAsset, Quantity)>,
    reserve: Quantity,
    balances: BTreeMap<u8, Quantity>,
    peers: Vec<u8>,
}

impl Chain {
    fn genesis() -> Self {
        let mut chain = Self {
            validators: Rows::new(),
            shares: Rows::new(),
            custody: Rows::new(),
            reserve: Quantity::zero(),
            balances: MONEY
                .iter()
                .map(|(seed, money)| (*seed, money.parse().unwrap()))
                .collect(),
            peers: Vec::new(),
        };
        for (lane, seed) in SEATS {
            chain.register(lane, seed, STAKE, GENESIS);
        }
        chain
    }

    fn register(&mut self, lane: u32, seed: u8, stake: u32, activation_height: u64) {
        let record = Registration {
            lane_id: LaneId::new(lane),
            validator: who(seed),
            peer_id: peer(seed),
            stake_account: who(seed),
            total_stake: Quantity::zero(),
            self_stake: Quantity::zero(),
            metadata: Metadata::default(),
            status: if activation_height == GENESIS {
                PublicLaneValidatorStatus::Active
            } else {
                PublicLaneValidatorStatus::PendingActivation(activation_height)
            },
            activation_height,
            election_exit_height: None,
            deactivation_height: None,
        };
        self.validators.insert(seat(lane, seed), record);
        if !self.peers.contains(&seed) {
            self.peers.push(seed);
        }
        self.bond(lane, seed, seed, stake);
    }

    fn bond(&mut self, lane: u32, validator: u8, staker: u8, amount: u32) {
        let amount = Quantity::from(amount);
        self.transfer(staker, BANK, &amount);
        let record = self.validators.get_mut(&seat(lane, validator)).unwrap();
        grow(&mut record.total_stake, &amount);
        if staker == validator {
            grow(&mut record.self_stake, &amount);
        }
        let position = self
            .shares
            .entry(share(lane, validator, staker))
            .or_insert_with(|| OldShare {
                lane_id: LaneId::new(lane),
                validator: who(validator),
                staker: who(staker),
                bonded: Quantity::zero(),
                pending_unbonds: BTreeMap::new(),
                metadata: Metadata::default(),
            });
        grow(&mut position.bonded, &amount);
        let held = self
            .custody
            .entry(seat(lane, validator))
            .or_insert_with(|| (escrow(), Quantity::zero()));
        grow(&mut held.1, &amount);
        grow(&mut self.reserve, &amount);
    }

    fn withdraw(&mut self, lane: u32, validator: u8, staker: u8, amount: u32, request: &str) {
        let amount = Quantity::from(amount);
        let record = self.validators.get_mut(&seat(lane, validator)).unwrap();
        shrink(&mut record.total_stake, &amount);
        if staker == validator {
            shrink(&mut record.self_stake, &amount);
        }
        let position = self.shares.get_mut(&share(lane, validator, staker));
        let position = position.unwrap();
        shrink(&mut position.bonded, &amount);
        let request_id = Hash::new(request);
        position.pending_unbonds.insert(
            request_id,
            OldWithdrawal {
                request_id,
                amount,
                release_at_ms: 1_800_000_000_000,
                slashable_through_height: 28_800,
                liability_release_height: 39_600,
            },
        );
    }

    /// The end of a withdrawal: the owner receives the money.
    fn receive(&mut self, lane: u32, validator: u8, staker: u8, request: &str) {
        let key = share(lane, validator, staker);
        let position = self.shares.get_mut(&key).unwrap();
        let request = position.pending_unbonds.remove(&Hash::new(request));
        let amount = request.unwrap().amount;
        if position.bonded.is_zero() && position.pending_unbonds.is_empty() {
            self.shares.remove(&key);
        }
        let held = self.custody.get_mut(&seat(lane, validator)).unwrap();
        shrink(&mut held.1, &amount);
        if held.1.is_zero() {
            self.custody.remove(&seat(lane, validator));
        }
        shrink(&mut self.reserve, &amount);
        self.transfer(BANK, staker, &amount);
    }

    /// The old release removes a balance that becomes zero and makes a missing one.
    fn transfer(&mut self, from: u8, to: u8, amount: &Quantity) {
        let balance = self.balances.get_mut(&from).unwrap();
        shrink(balance, amount);
        if balance.is_zero() {
            self.balances.remove(&from);
        }
        grow(self.balances.entry(to).or_default(), amount);
    }

    fn record(&mut self, lane: u32, seed: u8) -> &mut Registration {
        self.validators.get_mut(&seat(lane, seed)).unwrap()
    }
}

/// The undo rows: the former value of each row that differs, or `None` for a new row.
fn changed<'a, K: Ord, V: PartialEq>(
    before: &'a BTreeMap<K, V>,
    after: &'a BTreeMap<K, V>,
) -> BTreeMap<&'a K, Option<&'a V>> {
    before
        .keys()
        .chain(after.keys())
        .filter(|key| before.get(*key) != after.get(*key))
        .map(|key| (key, before.get(key)))
        .collect()
}

fn typed<T: norito::codec::Encode>(before: &Rows<T>, after: &Rows<T>) -> Cow<'static, str> {
    let coded = |rows: &Rows<T>| -> Rows<Vec<u8>> {
        rows.iter()
            .map(|(key, value)| (key.clone(), value.encode()))
            .collect()
    };
    let blob = |bytes: &Vec<u8>| format!(r#"{{"encoded_hex":"{}"}}"#, hex::encode(bytes));
    let row = |key: &Vec<u8>, value: Option<&Vec<u8>>| {
        let value = value.map_or_else(|| "null".to_owned(), blob);
        format!(r#"{{"key":{},"value":{value}}}"#, blob(key))
    };
    let (before, after) = (coded(before), coded(after));
    let undo: Vec<_> = changed(&before, &after)
        .into_iter()
        .map(|(key, value)| row(key, value))
        .collect();
    let rows: Vec<_> = after
        .iter()
        .map(|(key, value)| row(key, Some(value)))
        .collect();
    Cow::Owned(format!(
        r#"{{"revert":[{}],"blocks":[{}]}}"#,
        undo.join(","),
        rows.join(",")
    ))
}

type Texts = BTreeMap<String, String>;

fn named(before: &Texts, after: &Texts) -> Cow<'static, str> {
    let undo: Vec<_> = changed(before, after)
        .into_iter()
        .map(|(key, value)| match value {
            None => format!(r#""{key}":null"#),
            Some(value) => format!(r#""{key}":{{"value":{value}}}"#),
        })
        .collect();
    let rows: Vec<_> = after
        .iter()
        .map(|(key, value)| format!(r#""{key}":{value}"#))
        .collect();
    Cow::Owned(format!(
        r#"{{"revert":{{{}}},"blocks":{{{}}}}}"#,
        undo.join(","),
        rows.join(",")
    ))
}

fn balances(chain: &Chain) -> Texts {
    let row = |(seed, money): (&u8, &Quantity)| {
        let key = format!("{}#{}", definition(), name(*seed));
        (key, format!(r#""{money}""#))
    };
    chain.balances.iter().map(row).collect()
}

/// The two roles of each registered key. The order of the fields is not that of the alphabet.
fn keys(chain: &Chain) -> Texts {
    let rows = chain.peers.iter().flat_map(|seed| {
        ["Committee", "Validator"].map(|role| {
            let row = format!(
                r#"{{"role":"{role}","public_key":"{}","activation_height":1}}"#,
                peer(*seed)
            );
            (format!("{role}:{seed}"), row)
        })
    });
    rows.collect()
}

fn index(chain: &Chain) -> Texts {
    let row = |seed: &u8| {
        let ids = format!(r#"["Validator:{seed}","Committee:{seed}"]"#);
        (peer(*seed).to_string(), ids)
    };
    chain.peers.iter().map(row).collect()
}

fn list(seeds: &[u8]) -> String {
    let peers: Vec<_> = seeds
        .iter()
        .map(|seed| format!(r#""{}""#, peer(*seed)))
        .collect();
    format!("[{}]", peers.join(","))
}

/// A committee that was chosen for a later epoch, and how its preparation ended.
fn chosen(epoch: u64, seeds: &[u8], outcome: &str) -> String {
    let members: Vec<_> = seeds
        .iter()
        .map(|seed| format!(r#"{{"validator":"{}"}}"#, peer(*seed)))
        .collect();
    format!(
        concat!(
            r#"{{"preparation":{{"target_epoch":{},"first_height":{},"committee":[{}]}},"#,
            r#""credentials":null,"readiness":[],"outcome":{}}}"#
        ),
        epoch,
        first_height(epoch),
        members.join(","),
        outcome
    )
}

fn first_height(epoch: u64) -> u64 {
    3600 * epoch + 1
}

/// The table of prepared committees with these undo rows and present rows.
fn elections(undo: &[(u64, Option<&String>)], rows: &[(u64, &String)]) -> Cow<'static, str> {
    let undo: Vec<_> = undo
        .iter()
        .map(|(epoch, row)| match row {
            None => format!(r#""{epoch}":null"#),
            Some(row) => format!(r#""{epoch}":{{"value":{row}}}"#),
        })
        .collect();
    let rows: Vec<_> = rows
        .iter()
        .map(|(epoch, row)| format!(r#""{epoch}":{row}"#))
        .collect();
    Cow::Owned(format!(
        r#"{{"revert":{{{}}},"blocks":{{{}}}}}"#,
        undo.join(","),
        rows.join(",")
    ))
}

/// The entry of the archive for a prepared committee.
fn ended(epoch: u64, row: &str, undo: bool) -> Archived {
    Archived {
        table: ELECTIONS,
        key: epoch.to_string(),
        owner: String::new(),
        why: "a committee that was chosen and never took office; it names a validator whose \
              registration ends, and the row stays as history",
        signed: false,
        undo,
        sha256: Archived::digest(row),
        kept: true,
        detail: String::new(),
    }
}

/// The advert of a machine that `seed` offers for hosted services.
fn advert(seed: u8) -> String {
    format!(
        r#"{{"validator_account_id":"{}","peer_id":"{}","max_cpu_millis":4000}}"#,
        name(seed),
        peer(seed)
    )
}

const RETAINED: &str = r#"{"epoch":6,"decision":{"kind":"retain_and_cancel","value":null}}"#;

/// The parts of the old State that the step reads.
struct Cut {
    state: Parts<'static>,
    world: Parts<'static>,
}

/// The State whose last block turned `before` into `after`.
fn cut(before: &Chain, after: &Chain) -> Cut {
    let reserve = |chain: &Chain| Rows::from([(escrow().encode(), chain.reserve.clone())]);
    let committee = format!(r#"{{"revert":null,"blocks":{}}}"#, list(&[1, 2]));
    let mut state = Parts::from([
        (VALIDATORS, typed(&before.validators, &after.validators)),
        (SHARES, typed(&before.shares, &after.shares)),
        (CUSTODY, typed(&before.custody, &after.custody)),
        (RESERVES, typed(&reserve(before), &reserve(after))),
    ]);
    for name in OFFICES_IN_STATE {
        state.insert(name, Cow::Owned(committee.clone()));
    }

    let accounts: Texts = MONEY
        .iter()
        .map(|(seed, _)| (name(*seed), "{}".to_owned()))
        .collect();
    let elections = Texts::from([
        ("6".to_owned(), chosen(6, &[1, 2], RETAINED)),
        ("7".to_owned(), chosen(7, &[1, 2], "null")),
    ]);
    let undo = if before.peers == after.peers {
        "null".to_owned()
    } else {
        format!(r#"{{"value":{}}}"#, list(&before.peers))
    };
    let mut world: Parts<'static> = OFFICES_IN_WORLD
        .iter()
        .chain([&HOSTS])
        .map(|name| (*name, Cow::Borrowed(r#"{"revert":{},"blocks":{}}"#)))
        .collect();
    world.insert("parameters", parameters(""));
    world.insert("accounts", named(&accounts, &accounts));
    world.insert("assets", named(&balances(before), &balances(after)));
    world.insert(
        "peers",
        Cow::Owned(format!(
            r#"{{"revert":{undo},"blocks":{}}}"#,
            list(&after.peers)
        )),
    );
    world.insert("consensus_keys", named(&keys(before), &keys(after)));
    world.insert("consensus_keys_by_pk", named(&index(before), &index(after)));
    world.insert(ELECTIONS, named(&elections, &elections));
    world.insert(
        "asset_definitions",
        Cow::Owned(format!(
            r#"{{"revert":{{}},"blocks":{{"{}":{{"spec":{{"scale":9}},"balance_scope_policy":"Global"}}}}}}"#,
            definition()
        )),
    );
    Cut { state, world }
}

/// The parameters that name the currency, and one more.
fn parameters(other: &str) -> Cow<'static, str> {
    Cow::Owned(format!(
        concat!(
            r#"{{"revert":null,"blocks":{{"custom":{{{}"sumeragi_npos_parameters":"#,
            r#"{{"id":"sumeragi_npos_parameters","payload":{{"xor_asset_definition_id":"{}"}}}}}}}}}}"#
        ),
        other,
        definition()
    ))
}

impl Cut {
    fn settle(&mut self) -> Done<Settlement> {
        self.settle_at(HEIGHT)
    }

    fn settle_at(&mut self, height: u64) -> Done<Settlement> {
        settle(&mut self.state, &mut self.world, height)
    }

    /// The refusal. It must leave every table as it was.
    fn refusal(&mut self) -> String {
        self.refusal_at(HEIGHT)
    }

    fn refusal_at(&mut self, height: u64) -> String {
        let (state, world) = (self.state.clone(), self.world.clone());
        let refusal = self
            .settle_at(height)
            .err()
            .expect("the State must be refused");
        assert_eq!((&self.state, &self.world), (&state, &world));
        assert_eq!(u32::from(Unsettled(String::new())), 1762);
        let text = refusal.to_string();
        assert!(text.starts_with("1762 "), "{text}");
        text
    }

    /// All balances after the last block and before it.
    fn balances(&self) -> [BTreeMap<String, Quantity>; 2] {
        let table: Value = json::from_str(&self.world["assets"]).unwrap();
        let rows = |image: &str| table.get(image).unwrap().as_object().unwrap().clone();
        let read = |value: &Value| json::from_value::<Quantity>(value.clone()).unwrap();
        let after: BTreeMap<_, _> = rows("blocks")
            .iter()
            .map(|(key, value)| (key.clone(), read(value)))
            .collect();
        let mut before = after.clone();
        for (key, row) in &rows("revert") {
            match row.get("value") {
                Some(value) => before.insert(key.clone(), read(value)),
                None => before.remove(key),
            };
        }
        [after, before]
    }

    /// The principals and the bindings that the import takes from these tables.
    fn derived(&self) -> Result<String, u32> {
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let bank = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[b"genesis authority"]);
        let addresses = [1, 2, 3, 6]
            .map(|seed| (name(seed), who(seed).account_id().unwrap().to_string()))
            .into_iter()
            .chain([(name(BANK), bank.to_string())])
            .collect();
        derive(
            &self.state,
            &self.world,
            &addresses,
            (HEIGHT, [1; 32], [2; 32]),
        )
        .map(|made| format!("{made:?}"))
    }
}

/// Settle, and compare with the State of the genesis in both images.
fn restored(before: &Chain, after: &Chain) -> Settlement {
    let genesis = cut(&Chain::genesis(), &Chain::genesis());
    let mut settled = cut(before, after);
    let settlement = settled.settle().unwrap();
    assert_eq!(settled.state, genesis.state);
    for (name, text) in &genesis.world {
        if *name != "assets" {
            assert_eq!(settled.world[name], *text, "{name}");
        }
    }
    assert_eq!(settled.balances(), genesis.balances());
    settlement
}

fn staked() -> Chain {
    let mut chain = Chain::genesis();
    chain.bond(0, 1, 6, 30);
    chain
}

#[test]
fn a_stake_of_another_account_goes_back_to_it() {
    let chain = staked();
    let lines = restored(&chain, &chain).lines();
    let line = format!(
        "returned_stake lane=0 validator={} owner={} bonded=30 withdrawals=0 waiting=0",
        name(1),
        name(6)
    );
    let digest = hex::encode(hash(format!("{line}\n").as_bytes()));
    let sum = format!(
        "returned_stakes=1 withdrawals=0 removed_validators=0 returned_sum=30 \
         returned_stakes_sha256={digest}"
    );
    assert_eq!(lines, [line, sum]);
}

#[test]
fn an_open_withdrawal_is_paid_with_the_rest_of_the_stake() {
    let mut chain = staked();
    chain.withdraw(0, 1, 6, 10, "first");
    chain.withdraw(0, 1, 6, 5, "second");
    let lines = restored(&chain, &chain).lines();
    assert!(lines[0].ends_with("bonded=15 withdrawals=2 waiting=15"));
    assert!(lines[1].starts_with("returned_stakes=1 withdrawals=2 removed_validators=0 "));
    assert!(lines[1].contains(" returned_sum=30 "));
}

/// Account 7 has staked everything, so it has no balance row any more. Validator 2 also holds a
/// stake with validator 1, and keeps only its own.
#[test]
fn stakes_with_several_validators_on_both_lanes_go_back() {
    let mut chain = staked();
    chain.bond(0, 2, 6, 20);
    chain.bond(5, 1, 7, 40);
    chain.bond(5, 2, 7, 60);
    chain.bond(0, 1, 2, 3);
    assert!(!cut(&chain, &chain).world["assets"].contains(&name(7)));
    let lines = restored(&chain, &chain).lines();
    assert_eq!(lines.len(), 6);
    assert!(lines[5].starts_with("returned_stakes=5 withdrawals=0 removed_validators=0 "));
    assert!(lines[5].contains(" returned_sum=153 "));
}

/// The undo rows of the last block must restore a State that is settled too.
#[test]
fn acts_in_the_last_block_are_settled_in_both_images() {
    let mut before = staked();
    before.withdraw(0, 1, 6, 10, "first");
    let mut after = before.clone();
    after.receive(0, 1, 6, "first");
    after.withdraw(0, 1, 6, 20, "second");
    after.bond(5, 2, 7, 100);
    let lines = restored(&before, &after).lines();
    assert!(lines[2].contains(" returned_sum=120 "));

    // The first stake of the network, and the end of the last one.
    let genesis = Chain::genesis();
    restored(&genesis, &staked());
    let mut leaving = Chain::genesis();
    leaving.bond(0, 1, 7, 100);
    leaving.withdraw(0, 1, 7, 100, "all");
    let lines = restored(&leaving, &genesis).lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("returned_stakes=0 "));
}

#[test]
fn a_validator_without_an_office_is_removed_and_paid() {
    let mut alone = Chain::genesis();
    alone.register(0, 3, 1, LATER);
    let lines = restored(&alone, &alone).lines();
    let line = format!(
        "removed_validator lane=0 validator={} peer={}",
        name(3),
        peer(3)
    );
    assert_eq!(lines[0], line);
    assert!(lines[2].starts_with("returned_stakes=1 withdrawals=0 removed_validators=1 "));
    // Its registration is in the last block.
    restored(&Chain::genesis(), &alone);

    let mut followed = alone.clone();
    followed.register(5, 3, 2, LATER);
    followed.register(5, 4, 5, LATER);
    followed.bond(0, 3, 6, 10);
    followed.withdraw(0, 3, 3, 1, "own");
    let lines = restored(&followed, &followed).lines();
    assert!(lines.last().unwrap().contains(" removed_validators=3 "));

    // It left, and its stake is paid already.
    let mut left = alone.clone();
    left.withdraw(0, 3, 3, 1, "own");
    left.receive(0, 3, 3, "own");
    left.record(0, 3).status = PublicLaneValidatorStatus::Exited;
    let lines = restored(&left, &left).lines();
    assert!(lines[1].starts_with("returned_stakes=0 withdrawals=0 removed_validators=1 "));
}

#[test]
fn a_validator_with_an_office_is_not_removed() {
    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    let naming = format!(r#"{{"revert":null,"blocks":{}}}"#, list(&[1, 2, 3]));
    for name in OFFICES_IN_STATE {
        let mut elected = cut(&chain, &chain);
        elected.state.insert(name, Cow::Owned(naming.clone()));
        let text = elected.refusal();
        assert!(text.contains(&format!("the table {name} names")), "{text}");
    }
    for name in OFFICES_IN_WORLD {
        // The parameters must stay readable for the currency.
        let table = if name == "parameters" {
            parameters(&format!(r#""other":{},"#, list(&[3])))
        } else {
            Cow::Owned(naming.clone())
        };
        let mut elected = cut(&chain, &chain);
        elected.world.insert(name, table);
        let text = elected.refusal();
        assert!(text.contains(&format!("the table {name} names")), "{text}");
        let mut without = cut(&chain, &chain);
        without.world.remove(name);
        without.refusal();
    }

    // A genesis validator with a new registration is still in office. Nobody pays it back.
    let mut again = Chain::genesis();
    again.record(0, 1).activation_height = LATER;
    let text = cut(&again, &again).refusal();
    assert!(text.contains("uses the key"), "{text}");
    again.record(5, 1).activation_height = LATER;
    let text = cut(&again, &again).refusal();
    assert!(text.contains("the table commit_topology names"), "{text}");
}

/// The three States of a chain in which account 3 is a candidate that was chosen for epoch 8, by
/// the height of A: the tables of prepared committees and what of them ends with the cut.
///
/// Block 25,200 cancels epoch 7 and chooses epoch 8. Block 28,800 cancels epoch 8 and chooses
/// epoch 9. Ruling 30 refuses these two as A, but a dry conversion can stand there.
fn cuts() -> [(u64, Cow<'static, str>, Vec<Archived>); 4] {
    let retained =
        |epoch| format!(r#"{{"epoch":{epoch},"decision":{{"kind":"retain_and_cancel"}}}}"#);
    let open = |epoch, seeds: &[u8]| chosen(epoch, seeds, "null");
    let [seven, eight, nine] = [
        open(7, &[1, 2]),
        // The candidate has the seat of the genesis validator 2.
        open(8, &[1, 3]),
        open(9, &[2, 3]),
    ];
    let [seven_ended, eight_ended] = [
        chosen(7, &[1, 2], &retained(7)),
        chosen(8, &[1, 3], &retained(8)),
    ];
    [
        (
            25_200,
            elections(
                &[(7, Some(&seven)), (8, None)],
                &[(7, &seven_ended), (8, &eight)],
            ),
            vec![ended(8, &eight, false)],
        ),
        (
            25_201,
            elections(&[], &[(7, &seven_ended), (8, &eight)]),
            vec![ended(8, &eight, false)],
        ),
        (
            28_800,
            elections(
                &[(8, Some(&eight)), (9, None)],
                &[(7, &seven_ended), (8, &eight_ended), (9, &nine)],
            ),
            vec![ended(9, &nine, false), ended(8, &eight, true)],
        ),
        (
            28_801,
            elections(&[], &[(7, &seven_ended), (8, &eight_ended), (9, &nine)]),
            vec![ended(9, &nine, false)],
        ),
    ]
}

/// Finding 44. Anybody with a small stake can be chosen. The genesis validators keep their stakes
/// at each height, also the one whose seat the candidate would take.
#[test]
fn a_chosen_candidate_never_stops_the_cut() {
    let genesis = cut(&Chain::genesis(), &Chain::genesis());
    for (height, table, expected) in cuts() {
        let mut waiting = Chain::genesis();
        waiting.register(0, 3, 1, LATER);
        waiting.register(5, 4, 5, LATER);
        waiting.bond(0, 3, 6, 10);
        waiting.withdraw(0, 3, 6, 4, "some");
        // From block 28,801 on the candidate can call itself active. It still has no office.
        let mut active = waiting.clone();
        active.record(0, 3).status = PublicLaneValidatorStatus::Active;
        for (before, after) in [
            (&waiting, &waiting),
            (&waiting, &active),
            (&active, &active),
        ] {
            let mut settled = cut(before, after);
            settled.world.insert(ELECTIONS, table.clone());
            let settlement = settled.settle_at(height).unwrap();
            assert_eq!(settlement.archived(), expected, "{height}");
            let lines = settlement.lines();
            let numbers = "returned_stakes=3 withdrawals=1 removed_validators=2 returned_sum=16 ";
            assert!(lines.last().unwrap().starts_with(numbers), "{lines:?}");

            assert_eq!(settled.world[ELECTIONS], table, "the certified rows stay");
            assert_eq!(settled.state, genesis.state, "{height}");
            assert_eq!(settled.balances(), genesis.balances(), "{height}");
            for name in ["peers", "consensus_keys", "consensus_keys_by_pk"] {
                assert_eq!(settled.world[name], genesis.world[name], "{name}");
            }
        }
    }
}

/// The committee of today has only genesis validators. Its preparation goes on.
#[test]
fn a_prepared_committee_without_a_candidate_is_in_no_list() {
    let ordinary = cut(&Chain::genesis(), &Chain::genesis());
    let row = ordinary.world[ELECTIONS].clone();
    for chain in [Chain::genesis(), staked()] {
        let mut settled = cut(&chain, &chain);
        assert!(settled.settle_at(22_508).unwrap().archived().is_empty());
        assert_eq!(settled.world[ELECTIONS], row);
    }
    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    let mut settled = cut(&chain, &chain);
    assert!(settled.settle_at(22_508).unwrap().archived().is_empty());
    assert_eq!(settled.world[ELECTIONS], row);
}

#[test]
fn a_committee_that_took_office_or_waits_too_long_refuses_the_cut() {
    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    let refusal = |table: Cow<'static, str>, height| {
        let mut elected = cut(&chain, &chain);
        elected.world.insert(ELECTIONS, table);
        elected.refusal_at(height)
    };
    let open = chosen(8, &[1, 3], "null");
    let activated = chosen(
        8,
        &[1, 3],
        r#"{"decision":{"kind":"activate","value":null}}"#,
    );
    let took = "the committee of epoch 8 took office with the validator key";
    let text = refusal(elections(&[], &[(8, &activated)]), 28_801);
    assert!(text.contains(took), "{text}");
    // Only in one image.
    let text = refusal(elections(&[(8, Some(&open))], &[(8, &activated)]), 28_800);
    assert!(text.contains(took), "{text}");
    let text = refusal(elections(&[(8, Some(&activated))], &[]), 28_801);
    assert!(text.contains(took), "{text}");

    // Block 28,800 must decide about epoch 8. Before it the same row is no fault.
    let undecided = "epoch 8 begins with block 28801, and no block decided about it";
    let text = refusal(elections(&[], &[(8, &open)]), 28_800);
    assert!(text.contains(undecided), "{text}");
    let text = refusal(elections(&[(8, Some(&open))], &[]), 28_801);
    assert!(text.contains(undecided), "{text}");
    for (undo, height) in [(vec![], 28_799), (vec![(8, Some(&open))], 28_800)] {
        let rows = if undo.is_empty() {
            vec![(8, &open)]
        } else {
            vec![]
        };
        let mut elected = cut(&chain, &chain);
        elected.world.insert(ELECTIONS, elections(&undo, &rows));
        assert_eq!(elected.settle_at(height).unwrap().archived().len(), 1);
    }

    let unknown = chosen(8, &[1, 3], r#"{"decision":{"kind":"later"}}"#);
    let text = refusal(elections(&[], &[(8, &unknown)]), 25_201);
    assert!(text.contains("epoch 8 has an unknown form"), "{text}");
}

/// From block 28,801 on a candidate may offer a machine for hosted services. That is no office.
#[test]
fn the_host_advert_of_a_candidate_ends_with_its_registration() {
    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    chain.record(0, 3).status = PublicLaneValidatorStatus::Active;
    let entry = |raw: &str, undo| Archived {
        table: HOSTS,
        key: name(3),
        owner: name(3),
        why: "the host advert of a validator whose registration ends",
        signed: true,
        undo,
        sha256: Archived::digest(raw),
        kept: false,
        detail: String::new(),
    };
    let [first, second, theirs] = [advert(1), advert(2), advert(3)];
    let old = theirs.replace("4000", "2000");
    let undo = |row: &str| format!(r#""{}":{row}"#, name(3));
    let former = undo(&format!(r#"{{"value":{old}}}"#));
    let own = [(name(1), first), (name(2), second)];
    let kept = named(&own.clone().into(), &own.clone().into());
    for (undo, present, expected) in [
        (String::new(), Some(&theirs), vec![entry(&theirs, false)]),
        (undo("null"), Some(&theirs), vec![entry(&theirs, false)]),
        (
            former.clone(),
            Some(&theirs),
            vec![entry(&theirs, false), entry(&old, true)],
        ),
        (former, None, vec![entry(&old, true)]),
    ] {
        let mut rows = Texts::from(own.clone());
        rows.extend(present.map(|row| (name(3), row.clone())));
        let blocks = named(&rows, &rows);
        let table = blocks.replace(r#""revert":{}"#, &format!(r#""revert":{{{undo}}}"#));
        let mut settled = cut(&chain, &chain);
        settled.world.insert(HOSTS, Cow::Owned(table));
        assert_eq!(settled.settle_at(28_801).unwrap().archived(), expected);
        assert_eq!(settled.world[HOSTS], kept);
    }
}

/// Each change is one that the step must not hide. The text names it.
#[test]
fn a_changed_genesis_validator_and_a_wrong_row_refuse_the_cut() {
    let changes: [(fn(&mut Chain), &str); 16] = [
        (|c| c.bond(0, 1, 1, 1), "started with equal stakes"),
        (
            |c| c.withdraw(0, 1, 1, 1, "own"),
            "withdraws 1 of its own stake",
        ),
        (
            |c| c.record(0, 1).status = PublicLaneValidatorStatus::Exiting(5),
            "gave up its seat",
        ),
        (
            |c| c.record(0, 1).election_exit_height = Some(9),
            "gave up its seat",
        ),
        (
            |c| c.record(0, 1).deactivation_height = Some(9),
            "gave up its seat",
        ),
        (
            |c| c.record(0, 1).stake_account = who(2),
            "a registration of an unknown form",
        ),
        (
            |c| {
                c.register(0, 3, 1, LATER);
                c.record(0, 3).peer_id = peer(1);
            },
            "uses the key",
        ),
        (
            |c| grow(&mut c.record(0, 1).total_stake, &Quantity::from(1u32)),
            "has the total stake 38, but its shares add up to 37",
        ),
        (
            |c| grow(&mut c.record(0, 1).self_stake, &Quantity::from(1u32)),
            "has the own stake 8, but its shares add up to 7",
        ),
        (
            |c| {
                c.withdraw(0, 1, 6, 5, "none");
                let position = c.shares.get_mut(&share(0, 1, 6)).unwrap();
                for request in position.pending_unbonds.values_mut() {
                    request.amount = Quantity::zero();
                }
            },
            "a withdrawal of an unknown form",
        ),
        (
            |c| c.custody.get_mut(&seat(0, 1)).unwrap().1 = Quantity::from(36u32),
            "has 36 in custody, but its shares hold 37",
        ),
        (
            |c| c.custody.get_mut(&seat(0, 1)).unwrap().0.account = who(6),
            "or another account holds them",
        ),
        (
            |c| {
                c.custody.insert(seat(0, 6), (escrow(), Quantity::zero()));
            },
            "names a validator that is not registered",
        ),
        (
            |c| {
                let position = c.shares.remove(&share(0, 1, 6)).unwrap();
                c.shares.insert(share(0, 1, 7), position);
            },
            "has the key of another share",
        ),
        (
            |c| grow(&mut c.reserve, &Quantity::from(1u32)),
            "holds 59, but the genesis validators own 28 and the other accounts 30",
        ),
        (
            |c| shrink(&mut c.reserve, &Quantity::from(1u32)),
            "holds 57, but the genesis validators own 28 and the other accounts 30",
        ),
    ];
    for (change, expected) in changes {
        let mut chain = staked();
        change(&mut chain);
        let text = cut(&chain, &chain).refusal();
        assert!(text.contains(expected), "{expected}: {text}");
        // The same fault only before the last block, or only after it.
        cut(&staked(), &chain).refusal();
        cut(&chain, &staked()).refusal();
    }
    let mut other = Chain::genesis();
    other.record(0, 1).peer_id = peer(8);
    let text = cut(&other, &Chain::genesis()).refusal();
    assert!(text.contains("the last block changed"), "{text}");
}

/// The account also collects fees, so more money than the reserve row is no fault.
#[test]
fn one_unit_too_little_on_the_escrow_account_refuses_the_cut() {
    for (chain, reserve) in [(Chain::genesis(), 28u32), (staked(), 58)] {
        let mut exact = chain.clone();
        exact.balances.insert(BANK, Quantity::from(reserve));
        cut(&exact, &exact).settle().unwrap();

        let unit: Quantity = "0.000000001".parse().unwrap();
        let mut short = exact.clone();
        shrink(short.balances.get_mut(&BANK).unwrap(), &unit);
        let text = cut(&short, &short).refusal();
        let expected = format!(
            "holds {}.999999999, but the reserve row needs {reserve}",
            reserve - 1
        );
        assert!(text.contains(&expected), "{text}");
        cut(&exact, &short).refusal();
        cut(&short, &exact).refusal();
        let mut none = exact.clone();
        none.balances.remove(&BANK);
        cut(&none, &none).refusal();
    }
}

/// When any account changes its key, the old release writes every validator again. The undo rows
/// then equal the present rows.
#[test]
fn undo_rows_that_equal_the_present_rows_are_dropped() {
    let genesis = cut(&Chain::genesis(), &Chain::genesis());
    let expected = genesis.derived().unwrap();
    for name in [VALIDATORS, SHARES, CUSTODY, RESERVES] {
        let mut touched = cut(&Chain::genesis(), &Chain::genesis());
        let rows = genesis.state[name].strip_prefix(r#"{"revert":[],"blocks":"#);
        let rows = rows.and_then(|rows| rows.strip_suffix('}')).unwrap();
        let table = format!(r#"{{"revert":{rows},"blocks":{rows}}}"#);
        touched.state.insert(name, Cow::Owned(table));
        assert_eq!(touched.derived(), Err(1652));
        let lines = touched.settle().unwrap().lines();
        assert_eq!(lines, Settlement::default().lines());
        assert_eq!(touched.state, genesis.state);
        assert_eq!(touched.world, genesis.world);
        assert_eq!(touched.derived().as_ref(), Ok(&expected));
    }
}

/// The step before the import: what it refused or read as a ninth stake, it now reads as the
/// eight stakes of the genesis.
#[test]
fn the_import_reads_only_the_stakes_of_the_genesis_after_it() {
    let genesis = cut(&Chain::genesis(), &Chain::genesis());
    let expected = genesis.derived().unwrap();
    let chain = staked();
    let mut settled = cut(&chain, &chain);
    assert_eq!(settled.derived(), Err(1722));
    settled.settle().unwrap();
    assert_eq!(settled.derived().as_ref(), Ok(&expected));

    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    let mut settled = cut(&chain, &chain);
    assert_ne!(settled.derived().as_ref(), Ok(&expected));
    settled.settle().unwrap();
    assert_eq!(settled.derived().as_ref(), Ok(&expected));
}

#[test]
fn a_state_that_could_have_rewards_refuses_the_cut() {
    let registry = format!(
        r#""{}":{{}},"#,
        ValidationFeePolicyRegistryV1::PARAMETER_ID_STR
    );
    let mut candidate = Chain::genesis();
    candidate.register(0, 3, 1, LATER);
    for chain in [staked(), candidate] {
        let mut paying = cut(&chain, &chain);
        paying.world.insert("parameters", parameters(&registry));
        assert!(paying.refusal().contains("could have a reward"));
    }
    // Without stakes of others this step has nothing to decide.
    let mut paying = cut(&Chain::genesis(), &Chain::genesis());
    paying.world.insert("parameters", parameters(&registry));
    paying.settle().unwrap();
}

#[test]
fn an_owner_that_is_no_account_and_another_currency_refuse_the_cut() {
    let chain = staked();
    let mut unknown = cut(&chain, &chain);
    let accounts = unknown.world["accounts"].replace(&name(6), &name(66));
    unknown.world.insert("accounts", Cow::Owned(accounts));
    let text = unknown.refusal();
    assert!(text.contains(&format!("{} gets a stake back", name(6))));

    // The last block registered the account, but the State before it has a stake of it.
    let mut unknown = cut(&chain, &chain);
    let undo = format!(r#"{{"revert":{{"{}":null}},"#, name(6));
    let accounts = unknown.world["accounts"].replace(r#"{"revert":{},"#, &undo);
    unknown.world.insert("accounts", Cow::Owned(accounts));
    unknown.refusal();

    let mut other = cut(&chain, &chain);
    let mut uuid = [4; 16];
    uuid[6] = 0x43;
    uuid[8] = 0x83;
    let coin = AssetDefinitionId::from_uuid_bytes(uuid).unwrap();
    let text = other.world["parameters"].replace(&definition().to_string(), &coin.to_string());
    other.world.insert("parameters", Cow::Owned(text));
    let text = other.refusal();
    assert!(text.contains("not in the currency of the network"));
}

#[test]
fn a_table_of_an_unknown_form_refuses_the_cut() {
    let genesis = cut(&Chain::genesis(), &Chain::genesis());
    for name in [VALIDATORS, SHARES, CUSTODY, RESERVES] {
        let text = genesis.state[name].clone();
        for wrong in [
            text.replace(r#"{"revert":[],"#, "{"),
            text.replace(r#"{"revert":[],"#, r#"{"revert":[],"more":[],"#),
            text.replacen(r#""value":{"#, r#""more":1,"value":{"#, 1),
            text.replacen(r#"{"encoded_hex":""#, r#"{"encoded_hex":"00"#, 1),
            text.replacen(
                r#""value":{"encoded_hex":""#,
                r#""value":{"encoded_hex":"00"#,
                1,
            ),
            text.replace("[{", r#"[{"key":{"encoded_hex":"00"},"value":null},{"#),
        ] {
            assert_ne!(wrong, text);
            let mut changed = cut(&Chain::genesis(), &Chain::genesis());
            changed.state.insert(name, Cow::Owned(wrong));
            changed.refusal();
        }
        let mut missing = cut(&Chain::genesis(), &Chain::genesis());
        missing.state.remove(name);
        missing.refusal();
    }
    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    for name in ["peers", "consensus_keys", "consensus_keys_by_pk", "assets"] {
        for wrong in ["[]", "{}", r#"{"blocks":{},"revert":7}"#] {
            let mut changed = cut(&chain, &chain);
            changed.world.insert(name, Cow::Borrowed(wrong));
            changed.refusal();
        }
    }
}

/// The new release writes the key registry again and compares the bytes. It orders the roles by
/// their number, so the alphabet would give another text.
#[test]
fn the_remaining_keys_keep_their_exact_text() {
    let rows = |seed: u8| {
        ["Validator", "Committee"].map(|role| {
            format!(
                r#""{role}:{seed}":{{"public_key":"{}","activation_height":1,"a":"1.50"}}"#,
                peer(seed)
            )
        })
    };
    let kept = [rows(2), rows(1)].concat().join(",");
    let [first, second] = rows(3);
    let mut chain = Chain::genesis();
    chain.register(0, 3, 1, LATER);
    let mut settled = cut(&chain, &chain);
    let table = format!(
        r#"{{"revert":{{"Validator:3":null,"Committee:3":null}},"blocks":{{{first},{kept},{second}}}}}"#
    );
    settled.world.insert("consensus_keys", Cow::Owned(table));
    settled.settle().unwrap();
    assert_eq!(
        settled.world["consensus_keys"],
        format!(r#"{{"revert":{{}},"blocks":{{{kept}}}}}"#)
    );
}

#[test]
fn a_state_without_stakes_of_others_keeps_its_exact_bytes() {
    let mut ordinary = cut(&Chain::genesis(), &Chain::genesis());
    let same = cut(&Chain::genesis(), &Chain::genesis());
    let lines = ordinary.settle().unwrap().lines();
    assert_eq!((ordinary.state, ordinary.world), (same.state, same.world));
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with(
        "returned_stakes=0 withdrawals=0 removed_validators=0 returned_sum=0 \
         returned_stakes_sha256="
    ));

    // The State on which the comparison of both States has its own tests.
    let source = super::super::super::inventory::fixture::pair().source;
    let mut state = parts(&source).unwrap();
    let text = state.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    let same = (state.clone(), world.clone());
    settle(&mut state, &mut world, HEIGHT).unwrap();
    assert_eq!((state, world), same);
}

/// The captured tables of the original network: eight stakes of 10,000 and nothing to pay.
fn captured(folder: &str) {
    let folder = std::env::var(folder).expect("name the folder with the captured tables");
    let read = |scope: &str, name: &'static str| {
        let path = std::path::Path::new(&folder).join(format!("{scope}.{name}.json"));
        (name, Cow::Owned(std::fs::read_to_string(path).unwrap()))
    };
    let mut state = Parts::from([VALIDATORS, SHARES, CUSTODY, RESERVES].map(|n| read("state", n)));
    let mut world = Parts::from([read("world", "assets")]);
    let same = (state.clone(), world.clone());
    let lines = settle(&mut state, &mut world, 22_508).unwrap().lines();
    assert_eq!(lines, Settlement::default().lines());
    let rows = Images::<Registration>::read(&state, VALIDATORS).unwrap();
    assert_eq!(rows.after.len(), 8);
    let stake = Quantity::from(10_000u32);
    assert!(rows.after.values().all(|row| row.self_stake == stake));
    assert_eq!((state, world), same);
}

#[test]
#[ignore = "needs TAIRA_REAL_STATE"]
fn the_captured_state_at_22508_keeps_its_exact_bytes() {
    captured("TAIRA_REAL_STATE");
}

#[test]
#[ignore = "needs TAIRA_REAL_STATE_22483"]
fn the_captured_state_at_22483_keeps_its_exact_bytes() {
    captured("TAIRA_REAL_STATE_22483");
}
