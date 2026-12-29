//! Acts of an old network, for tests: another account stakes with a validator of the genesis,
//! and a new validator registers. Then the network chooses it for a later epoch, and it offers a
//! host.
//!
//! They work on the text of any old State without such stakes: on the pair in [`super::fixture`]
//! and on a captured State. No rule of the old release is checked, and nothing is signed.
//!
//! The cut pays everything back. So the State without the acts shows what the converted State
//! must hold, and no test computes it. Only the row of the chosen committee stays there.

use super::{
    old_stakes::{
        ELECTIONS, HOSTS, OldAsset, OldShare, OldValidator, OldWithdrawal, decoded, stored,
    },
    source::literal,
    *,
};
use iroha_adoption_import::{decode_retired_literal, retired_controller};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{account::AccountController, nexus::PublicLaneValidatorStatus};
use iroha_model_base::{metadata::Metadata, peer::PeerId};
use norito::{
    codec::Encode as _,
    json::{Map, Value},
};

type Rows = BTreeMap<Vec<u8>, Vec<u8>>;
/// Lane and validator.
type Seat = (LaneId, AccountController);

/// The accounts that act, by their old addresses.
pub(in crate::migration) struct Actors {
    /// Bonds 3 with a validator of the genesis and asks for 1 of it back.
    pub(in crate::migration) staker: String,
    /// Registers as a validator with a stake of 1. It can take office long after the cut.
    pub(in crate::migration) late: String,
}

pub(super) fn object<'a>(members: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let members: Vec<_> = members
        .into_iter()
        .map(|(name, text)| format!(r#""{name}":{text}"#))
        .collect();
    format!("{{{}}}", members.join(","))
}

/// The text of a State or of its World, with the exact text of each member.
pub(super) fn joined(members: &Parts<'_>) -> String {
    object(members.iter().map(|(name, text)| (*name, text.as_ref())))
}

fn blob(bytes: &[u8]) -> String {
    format!(r#"{{"encoded_hex":"{}"}}"#, hex::encode(bytes))
}

/// A stake table. It gets undo rows for what differs from `before`.
fn stake_table(before: &Rows, now: &Rows) -> String {
    let row = |key: &[u8], value: Option<&Vec<u8>>| {
        let value = value.map_or_else(|| "null".to_owned(), |value| blob(value));
        format!(r#"{{"key":{},"value":{value}}}"#, blob(key))
    };
    let undo: Vec<_> = now
        .iter()
        .filter(|(key, value)| before.get(*key) != Some(value))
        .map(|(key, _)| row(key, before.get(key)))
        .collect();
    let rows: Vec<_> = now
        .iter()
        .map(|(key, value)| row(key, Some(value)))
        .collect();
    format!(
        r#"{{"revert":[{}],"blocks":[{}]}}"#,
        undo.join(","),
        rows.join(",")
    )
}

/// `table` with one more row at its end. The other rows keep their exact text.
fn appended(table: &str, key: &str, row: &str, last_block: bool) -> String {
    let images = parts(table).unwrap();
    let add = |rows: &str, row: String| {
        let rows = rows.strip_suffix('}').unwrap();
        let comma = if rows == "{" { "" } else { "," };
        format!("{rows}{comma}{row}}}")
    };
    let undo = if last_block {
        add(&images["revert"], format!(r#""{key}":null"#))
    } else {
        images["revert"].to_string()
    };
    let rows = add(&images["blocks"], format!(r#""{key}":{row}"#));
    object([("revert", undo.as_str()), ("blocks", rows.as_str())])
}

/// Move money between balances. In the last block the former balances become undo rows, unless
/// the table has one already. Before it, both images change.
pub(super) fn moved<const N: usize>(
    table: &str,
    changes: [(&str, bool, u32); N],
    last_block: bool,
) -> String {
    let Ok(Value::Object(mut images)) = json::from_str(table) else {
        panic!("the balances are an object")
    };
    let mut take = |name: &str| match images.remove(name) {
        Some(Value::Object(rows)) => rows,
        _ => panic!("the balances have two images"),
    };
    let (mut undo, mut now): (Map, Map) = (take("revert"), take("blocks"));
    for (key, grows, amount) in changes {
        let amount = Quantity::from(amount);
        let change = |balance: &Value| {
            let balance: Quantity = json::from_value(balance.clone()).unwrap();
            let balance = if grows {
                balance.checked_add(&amount)
            } else {
                balance.checked_sub(&amount)
            };
            json::to_value(&balance.unwrap()).unwrap()
        };
        let wrapped = |value| Value::Object(Map::from([("value".to_owned(), value)]));
        let former = now[key].clone();
        now.insert(key.to_owned(), change(&former));
        let row = match undo.get(key) {
            None if last_block => wrapped(former),
            Some(row) if !last_block => wrapped(change(row.get("value").unwrap())),
            _ => continue,
        };
        undo.insert(key.to_owned(), row);
    }
    let [undo, now] = [undo, now].map(|rows| json::to_json(&Value::Object(rows)).unwrap());
    object([("revert", undo.as_str()), ("blocks", now.as_str())])
}

/// Do the acts in the four stake tables. Returns the balance that holds every stake.
fn act(tables: &mut [Rows; 4], staker: &AccountController, late: &Seat, peer: PeerId) -> OldAsset {
    let [validators, shares, custody, reserves] = tables;
    let grown = |sum: &Quantity, by: u32| sum.checked_add(&Quantity::from(by)).unwrap();
    let (lane, late) = late;
    let mut share =
        |validator: &AccountController, staker: &AccountController, bonded: u32, open| {
            let share = OldShare {
                lane_id: *lane,
                validator: validator.clone(),
                staker: staker.clone(),
                bonded: Quantity::from(bonded),
                pending_unbonds: open,
                metadata: Metadata::default(),
            };
            let key = (*lane, validator.clone(), staker.clone()).encode();
            assert!(shares.insert(key, share.encode()).is_none());
        };

    let mut records = validators
        .values()
        .map(|row| decoded::<OldValidator>(row).unwrap());
    let mut record = records
        .find(|record| record.lane_id == *lane && record.validator != *staker)
        .unwrap();
    let seat = (*lane, record.validator.clone()).encode();
    record.total_stake = grown(&record.total_stake, 2);
    validators.insert(seat.clone(), record.encode());
    let request_id = Hash::new("one of three");
    let withdrawal = OldWithdrawal {
        request_id,
        amount: Quantity::from(1u32),
        release_at_ms: 1_800_000_000_000,
        slashable_through_height: 28_800,
        liability_release_height: 39_600,
    };
    let open = BTreeMap::from([(request_id, withdrawal)]);
    share(&record.validator, staker, 2, open);
    let (escrow, held): (OldAsset, Quantity) = decoded(&custody[&seat]).unwrap();
    custody.insert(seat, (escrow.clone(), grown(&held, 3)).encode());

    let seat = (*lane, late.clone()).encode();
    let registration = OldValidator {
        lane_id: *lane,
        validator: late.clone(),
        peer_id: peer,
        stake_account: late.clone(),
        total_stake: Quantity::from(1u32),
        self_stake: Quantity::from(1u32),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::PendingActivation(u64::MAX),
        activation_height: u64::MAX,
        election_exit_height: None,
        deactivation_height: None,
    };
    let former = validators.insert(seat.clone(), registration.encode());
    assert!(former.is_none(), "this account is a validator already");
    share(late, late, 1, BTreeMap::new());
    custody.insert(seat, (escrow.clone(), Quantity::from(1u32)).encode());
    for reserve in reserves.values_mut() {
        let sum: Quantity = decoded(reserve).unwrap();
        *reserve = grown(&sum, 4).encode();
    }
    escrow
}

/// The three registries of peers with one more key.
fn registered(world: &Parts<'_>, peer: &str, last_block: bool) -> [(&'static str, String); 3] {
    let id = r#"{"role":"Validator","name":"late"}"#;
    let key = format!(r#"{{"id":{id},"public_key":"{peer}"}}"#);
    let ids = format!("[{id}]");
    let images = parts(&world["peers"]).unwrap();
    assert_eq!(images["revert"], "null", "the last block changed the peers");
    let former = images["blocks"].as_ref();
    let undo = if last_block {
        object([("value", former)])
    } else {
        "null".to_owned()
    };
    let list = former.strip_suffix(']').unwrap();
    let list = format!(r#"{list},"{peer}"]"#);
    let more = |table: &str, name: &str, row: &str| appended(&world[table], name, row, last_block);
    [
        (
            "peers",
            object([("revert", undo.as_str()), ("blocks", list.as_str())]),
        ),
        (
            "consensus_keys",
            more("consensus_keys", "Validator:late", &key),
        ),
        (
            "consensus_keys_by_pk",
            more("consensus_keys_by_pk", peer, &ids),
        ),
    ]
}

/// The key of the late validator.
fn late_peer() -> PeerId {
    let peer = KeyPair::from_seed(vec![77; 32], Algorithm::BlsNormal);
    PeerId::new(peer.public_key().clone())
}

/// The State after its network chose the late validator for epoch 8, and after the account `late`
/// offered a host with the key of that validator. With `last_block` the block A changed the offer.
/// `converted`: only what the converted State holds of it.
///
/// The rows have the members that a rule of the conversion reads, and few others.
pub(super) fn chosen(state: &str, late: &str, last_block: bool, converted: bool) -> String {
    let peer = late_peer();
    let peer = peer.public_key();
    let statements = if converted {
        r#","pq_readiness":[]"#
    } else {
        ""
    };
    let committee = format!(
        concat!(
            r#"{{"8":{{"preparation":{{"target_epoch":8,"first_height":28801,"#,
            r#""last_height":32400,"committee":[{{"validator":"{}"}}]}},"#,
            r#""credentials":null,"readiness":[],"outcome":null{}}}}}"#
        ),
        peer, statements
    );
    let offer = |name| format!(r#"{{"host":"{name}","peer_id":"{peer}"}}"#);
    let offers = |row: String| format!(r#"{{"{late}":{row}}}"#);
    let former = format!(r#"{{"value":{}}}"#, offer("first"));
    let (undo, offers) = match (converted, last_block) {
        (true, _) => ("{}".to_owned(), "{}".to_owned()),
        (false, true) => (offers(former), offers(offer("second"))),
        (false, false) => ("{}".to_owned(), offers(offer("first"))),
    };

    let mut members = parts(state).unwrap();
    let text = members.remove("world").unwrap();
    let mut world = parts(&text).unwrap();
    for (name, undo, rows) in [
        (ELECTIONS, "{}", &committee),
        (HOSTS, undo.as_str(), &offers),
    ] {
        let table = object([("revert", undo), ("blocks", rows.as_str())]);
        let empty = world.insert(name, Cow::Owned(table)).unwrap();
        assert_eq!(empty, r#"{"revert":{},"blocks":{}}"#, "{name}");
    }
    let world = joined(&world);
    members.insert("world", Cow::Owned(world));
    joined(&members)
}

/// The State `old` after the acts of [`Actors`], before the last block or in it. The acts belong
/// to the first lane.
pub(in crate::migration) fn staked(old: &str, actors: &Actors, last_block: bool) -> String {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut state = parts(old).unwrap();
    let world = state.remove("world").unwrap();
    let mut world = parts(&world).unwrap();
    let who = |address: &str| {
        let id = decode_retired_literal(address, TAIRA_DISCRIMINANT).unwrap();
        retired_controller(&id).unwrap()
    };
    let (staker, late) = (who(&actors.staker), who(&actors.late));
    let peer = late_peer();

    let names = [VALIDATORS, SHARES, CUSTODY, RESERVES];
    let before = names.map(|name| {
        let [now, before] = stored(&state, name).unwrap();
        assert!(now == before, "{name} has undo rows");
        now
    });
    let mut now = before.clone();
    let escrow = act(&mut now, &staker, &(LaneId::new(0), late), peer.clone());

    let balance = |owner: &str| format!("{}#{owner}", escrow.definition);
    let bank = balance(&literal(&escrow.account).unwrap());
    let changes = [
        (balance(&actors.staker), false, 3),
        (balance(&actors.late), false, 1),
        (bank, true, 4),
    ];
    let changes = changes
        .each_ref()
        .map(|(key, grows, amount)| (key.as_str(), *grows, *amount));
    let balances = moved(&world["assets"], changes, last_block);
    let peers = registered(&world, &peer.public_key().to_string(), last_block);
    world.insert("assets", Cow::Owned(balances));
    world.extend(peers.map(|(name, text)| (name, Cow::Owned(text))));
    for ((name, before), now) in names.into_iter().zip(&before).zip(&now) {
        // A row that was there before the last block has no undo row.
        let before = if last_block { before } else { now };
        state.insert(name, Cow::Owned(stake_table(before, now)));
    }
    let world = joined(&world);
    state.insert("world", Cow::Owned(world));
    joined(&state)
}

/// Two accounts of a captured State that can act: they hold the staked currency, A did not
/// change their balances, and no stake table names them.
pub(in crate::migration) fn able(old: &str) -> Actors {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let state = parts(old).unwrap();
    let world = world(&state).unwrap();
    let [reserves, _] = stored(&state, RESERVES).unwrap();
    let escrow: OldAsset = decoded(reserves.keys().next().unwrap()).unwrap();
    let [validators, _] = stored(&state, VALIDATORS).unwrap();
    let mut busy: BTreeSet<_> = validators
        .values()
        .map(|row| literal(&decoded::<OldValidator>(row).unwrap().validator).unwrap())
        .collect();
    busy.insert(literal(&escrow.account).unwrap());
    let [balances, undo] = source::images(&world, "assets").unwrap();
    let enough = Quantity::from(10u32);
    let mut able = balances.iter().filter_map(|(key, balance)| {
        let (definition, owner) = key.split_once('#')?;
        let balance: Quantity = json::from_value(balance.clone()).ok()?;
        (definition == escrow.definition.to_string()
            && !owner.contains('#')
            && balance >= enough
            && !undo.contains_key(key)
            && !busy.contains(owner))
        .then(|| owner.to_owned())
    });
    Actors {
        staker: able.next().unwrap(),
        late: able.next().unwrap(),
    }
}
