use super::super::TAIRA_DISCRIMINANT;
use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, KeyPair};
use norito::codec::Encode as _;

fn key(seed: u8, algorithm: Algorithm) -> iroha_crypto::PublicKey {
    KeyPair::from_seed(vec![seed; 32], algorithm)
        .public_key()
        .clone()
}

fn who(seed: u8) -> AccountController {
    AccountController::single(key(seed, Algorithm::Ed25519))
}

fn addresses() -> Addresses {
    [1, 2, 9]
        .map(who)
        .iter()
        .map(|old| {
            let bytes = predecessor_id_bytes(old).unwrap();
            (
                retired_literal(&bytes, TAIRA_DISCRIMINANT).unwrap(),
                old.account_id().unwrap().to_string(),
            )
        })
        .collect()
}

fn definition() -> AssetDefinitionId {
    let mut uuid = [3; 16];
    uuid[6] = 0x43;
    uuid[8] = 0x83;
    AssetDefinitionId::from_uuid_bytes(uuid).unwrap()
}

fn validator(lane: u32, seed: u8) -> OldValidator {
    OldValidator {
        lane_id: LaneId::new(lane),
        validator: who(seed),
        peer_id: PeerId::new(key(seed, Algorithm::BlsNormal)),
        stake_account: who(seed),
        total_stake: Quantity::from(7u32),
        self_stake: Quantity::from(7u32),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    }
}

fn escrow() -> OldAsset {
    OldAsset {
        account: who(9),
        definition: definition(),
        scope: AssetBalanceScope::Global,
    }
}

fn storage(rows: &[(Vec<u8>, Vec<u8>)]) -> String {
    let rows: Vec<_> = rows
        .iter()
        .map(|(key, value)| {
            format!(
                r#"{{"key":{{"encoded_hex":"{}"}},"value":{{"encoded_hex":"{}"}}}}"#,
                hex::encode(key),
                hex::encode(value)
            )
        })
        .collect();
    format!(r#"{{"revert":[],"blocks":[{}]}}"#, rows.join(","))
}

const SEATS: [(u32, u8); 4] = [(0, 1), (0, 2), (5, 1), (5, 2)];

fn tables(seats: &[(u32, u8)]) -> (String, String) {
    let key = |(lane, seed): (u32, u8)| (LaneId::new(lane), who(seed)).encode();
    let validators: Vec<_> = seats
        .iter()
        .map(|seat| (key(*seat), validator(seat.0, seat.1).encode()))
        .collect();
    let custody: Vec<_> = seats
        .iter()
        .map(|seat| (key(*seat), (escrow(), Quantity::from(7u32)).encode()))
        .collect();
    (storage(&validators), storage(&custody))
}

fn binding(lane: u32, digests: &[String; 2]) -> String {
    format!(
        r#"{{"owner_lane":{lane},"validator":{},"activation_height":1,"tenure":{}}}"#,
        digests[0], digests[1]
    )
}

fn old(lane: u32, seed: u8) -> [String; 2] {
    old_digests(&validator(lane, seed), &escrow()).unwrap()
}

/// The digests that Core computes from the target's own records.
fn new(lane: u32, seed: u8) -> [String; 2] {
    new_with(lane, seed, who(9).account_id().unwrap())
}

/// On Taira the escrow is a protocol account without a signing key.
fn protocol_escrow() -> AccountId {
    use iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY;
    AccountId::protocol(LOCALNET_GAS_CUSTODY, &[b"genesis authority"])
}

fn new_with(lane: u32, seed: u8, escrow: AccountId) -> [String; 2] {
    let id = who(seed).account_id().unwrap();
    let source = validator(lane, seed);
    let record = PublicLaneValidatorRecord {
        lane_id: source.lane_id,
        validator: id.clone(),
        peer_id: source.peer_id,
        stake_account: id,
        total_stake: source.total_stake,
        self_stake: source.self_stake,
        metadata: source.metadata,
        status: source.status,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    let asset = AssetId::with_scope(definition(), escrow, AssetBalanceScope::Global);
    let bound = SumeragiLaneStakeBinding::from_record(&record, &asset).unwrap();
    [
        text(&bound.validator).unwrap(),
        text(&bound.tenure).unwrap(),
    ]
}

type Digests = fn(u32, u8) -> [String; 2];

/// One open lane, two obligations with signers and a retired one without, in both images.
fn lanes(digests: Digests) -> String {
    let signers = |owner: u32| {
        format!(
            r#"[{{"signer":0,"binding":{}}},{{"signer":1,"binding":{}}}]"#,
            binding(owner, &digests(owner, 2)),
            binding(owner, &digests(owner, 1))
        )
    };
    let state = |merged: u32| {
        format!(
            concat!(
                r#"{{"lanes":[{{"lane":5,"committee":["a","b"],"closing":null,"merged":{m}}}],"#,
                r#""custody":[{{"lane":1,"merged":0,"signer_count":4,"signers":{a},"retired_at":null}},"#,
                r#"{{"lane":5,"merged":{m},"signer_count":4,"signers":{b},"retired_at":null}},"#,
                r#"{{"lane":6,"merged":2,"signer_count":4,"signers":[],"retired_at":12}}],"#,
                r#""samples":[],"last_transition":0,"incarnations":3}}"#
            ),
            m = merged,
            a = signers(0),
            b = signers(5),
        )
    };
    format!(
        r#"{{"revert":{{"value":{}}},"blocks":{}}}"#,
        state(1344),
        state(1345)
    )
}

fn run(raw: &str, seats: &[(u32, u8)]) -> Checked<String> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (validators, custody) = tables(seats);
    let stake = Stake {
        validators: &validators,
        custody: &custody,
    };
    convert(raw, stake, &addresses())
}

fn check(source: &str, target: &str) -> Checked<()> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (validators, custody) = tables(&SEATS);
    let stake = Stake {
        validators: &validators,
        custody: &custody,
    };
    verify(source, target, stake, &addresses())
}

/// One small network for the tests of the whole comparison.
pub(in super::super) struct Sample {
    /// Old literals of the two validators and of the account that holds the stakes.
    pub(in super::super) accounts: [String; 3],
    pub(in super::super) validators: String,
    pub(in super::super) custody: String,
    pub(in super::super) source: String,
    pub(in super::super) target: String,
}

pub(in super::super) fn sample() -> Sample {
    let (validators, custody) = tables(&SEATS);
    Sample {
        accounts: [1, 2, 9].map(|seed| {
            let bytes = predecessor_id_bytes(&who(seed)).unwrap();
            retired_literal(&bytes, TAIRA_DISCRIMINANT).unwrap()
        }),
        validators,
        custody,
        source: lanes(old),
        target: lanes(new),
    }
}

/// The text of an account ID depends on the network that the thread has entered. The second
/// derivation ran outside of the original network and refused every State with a stake (1098).
#[test]
fn the_lanes_are_compared_alike_on_a_thread_of_another_network() {
    let ids = {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        addresses()
    };
    let _other = ChainDiscriminantGuard::enter(753);
    assert_ne!(addresses(), ids, "this thread must print other IDs");
    let sample = sample();
    let stake = Stake {
        validators: &sample.validators,
        custody: &sample.custody,
    };
    assert_eq!(verify(&sample.source, &sample.target, stake, &ids), Ok(()));
}

#[test]
fn both_digests_of_every_binding_follow_the_converted_accounts() {
    let source = lanes(old);
    let expected = lanes(new);
    assert_ne!(source, expected);
    // Byte equality covers both images and every field that must not change.
    assert_eq!(run(&source, &SEATS).unwrap(), expected);
    check(&source, &expected).unwrap();
}

#[test]
fn the_stake_escrow_may_be_a_protocol_account_but_a_validator_may_not() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (validators, custody) = tables(&SEATS);
    let stake = Stake {
        validators: &validators,
        custody: &custody,
    };
    let literal = |seed| {
        retired_literal(
            &predecessor_id_bytes(&who(seed)).unwrap(),
            TAIRA_DISCRIMINANT,
        )
    };
    let mut ids = addresses();
    ids.insert(literal(9).unwrap(), protocol_escrow().to_string());
    assert_eq!(
        convert(&lanes(old), stake, &ids).unwrap(),
        lanes(|lane, seed| new_with(lane, seed, protocol_escrow()))
    );
    // Another signer in the place of the escrow is not a protocol account.
    ids.insert(
        literal(9).unwrap(),
        who(1).account_id().unwrap().to_string(),
    );
    assert_eq!(convert(&lanes(old), stake, &ids), Err(1098));
    let mut ids = addresses();
    ids.insert(literal(1).unwrap(), protocol_escrow().to_string());
    assert_eq!(convert(&lanes(old), stake, &ids), Err(1098));
}

#[test]
fn a_binding_needs_exactly_one_stake_tenure() {
    let source = lanes(old);
    // The stake of one signer is gone from the source tables.
    assert_eq!(run(&source, &SEATS[..3]), Err(1656));
    // The two digests belong to different accounts.
    let mixed = source.replace(&old(5, 1)[1], &old(5, 2)[1]);
    assert_eq!(run(&mixed, &SEATS), Err(1656));
    // The same digests cannot stand for a different owner lane.
    let moved_lane = source.replace(r#""owner_lane":5"#, r#""owner_lane":0"#);
    assert_eq!(run(&moved_lane, &SEATS), Err(1656));
    // The right account with another activation height.
    let moved = source.replace(r#""activation_height":1"#, r#""activation_height":2"#);
    assert_eq!(run(&moved, &SEATS), Err(1656));
    // An already converted table is not converted twice.
    assert_eq!(run(&lanes(new), &SEATS), Err(1656));
}

#[test]
fn a_target_may_differ_only_in_the_two_digests() {
    let source = lanes(old);
    let target = lanes(new);
    for (from, to) in [
        // Lane record: committee, frontier and lane.
        (r#""committee":["a","b"]"#, r#""committee":["b","a"]"#),
        (
            r#""closing":null,"merged":1345"#,
            r#""closing":null,"merged":1346"#,
        ),
        (r#""lanes":[{"lane":5"#, r#""lanes":[{"lane":7"#),
        // Custody: every kind of field besides the two digests.
        (r#""lane":6,"merged":2"#, r#""lane":6,"merged":3"#),
        (r#""signer_count":4"#, r#""signer_count":7"#),
        (r#""retired_at":12"#, r#""retired_at":null"#),
        (r#""signer":1"#, r#""signer":2"#),
        (r#""owner_lane":0"#, r#""owner_lane":1"#),
        (r#""activation_height":1"#, r#""activation_height":2"#),
        // Remaining fields of the cell.
        (r#""samples":[]"#, r#""samples":[1]"#),
        (r#""last_transition":0"#, r#""last_transition":1"#),
        (r#""incarnations":3"#, r#""incarnations":4"#),
    ] {
        let changed = target.replace(from, to);
        assert_ne!(changed, target, "{from}");
        assert_eq!(check(&source, &changed), Err(1658), "{from}");
    }
    // One digest is still the old one, or both are the source's.
    let half = target.replace(&new(5, 1)[1], &old(5, 1)[1]);
    assert_eq!(check(&source, &half), Err(1659));
    assert_eq!(check(&source, &source), Err(1659));
}

#[test]
fn a_closing_lane_refuses_the_cut() {
    let source = lanes(old);
    let closing = source.replace(
        r#""closing":null,"merged":1345"#,
        r#""closing":22512,"merged":1345"#,
    );
    assert_ne!(closing, source);
    assert_eq!(run(&closing, &SEATS), Err(1660));
}

#[test]
fn stake_tables_must_be_canonical_and_without_undo() {
    let (validators, custody) = tables(&SEATS);
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let run = |validators: &str| {
        let stake = Stake {
            validators,
            custody: &custody,
        };
        convert(&lanes(old), stake, &addresses())
    };
    assert_eq!(
        run(&validators.replace(r#""revert":[]"#, r#""revert":[1]"#)),
        Err(1652)
    );
    // A row under another account's key, and a row with trailing bytes.
    let swapped = [((LaneId::new(5), who(1)).encode(), validator(5, 2).encode())];
    assert_eq!(run(&storage(&swapped)), Err(1653));
    let mut long = validator(5, 1).encode();
    long.push(0);
    let long = [((LaneId::new(5), who(1)).encode(), long)];
    assert_eq!(run(&storage(&long)), Err(1653));
}

#[test]
fn the_lane_policy_must_be_the_same_bytes() {
    let parameters = |policy: &str| {
        format!(
            r#"{{"revert":null,"blocks":{{"block":1,"custom":{{"other":{{}},"sumeragi_lane_policy":{policy}}}}}}}"#
        )
    };
    let source = parameters(r#"{"payload":{"stall_window":64}}"#);
    same_policy(&source, &source).unwrap();
    // Other parameters are converted elsewhere and are not compared here.
    same_policy(
        &source,
        &source.replace(r#""other":{}"#, r#""other":{"a":1}"#),
    )
    .unwrap();
    let other = parameters(r#"{"payload":{"stall_window":65}}"#);
    assert_eq!(same_policy(&source, &other), Err(1662));
    let absent = source.replace("sumeragi_lane_policy", "another_policy");
    assert_eq!(same_policy(&source, &absent), Err(1662));
    assert_eq!(same_policy(&absent, &absent), Err(1662));
    // The undo image counts as well.
    let undo = source.replace(
        r#""revert":null"#,
        r#""revert":{"value":{"custom":{"sumeragi_lane_policy":1}}}"#,
    );
    same_policy(&undo, &undo).unwrap();
    assert_eq!(same_policy(&undo, &source), Err(1662));
}
