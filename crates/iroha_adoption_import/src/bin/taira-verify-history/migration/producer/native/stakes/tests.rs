//! Synthetic rows in the encoding of the old release: two validators on two lanes.
use super::super::TAIRA_DISCRIMINANT;
use super::*;
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard, protocol_domains::LOCALNET_GAS_CUSTODY},
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetId},
    nexus::PublicLaneValidatorStatus,
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::NumericSpec;
use norito::codec::Encode as _;
use std::{borrow::Cow, fmt::Write as _};

/// The complete old registration, so that a test can write rows that the importer refuses.
#[derive(Clone, norito::Encode)]
struct Registration {
    lane_id: LaneId,
    validator: AccountController,
    peer_id: PeerId,
    stake_account: AccountController,
    total_stake: Quantity,
    self_stake: Quantity,
    metadata: Metadata,
    status: PublicLaneValidatorStatus,
    activation_height: u64,
    election_exit_height: Option<u64>,
    deactivation_height: Option<u64>,
}

fn key(seed: u8, algorithm: Algorithm) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], algorithm)
        .public_key()
        .clone()
}
fn who(seed: u8) -> AccountController {
    AccountController::single(key(seed, Algorithm::Ed25519))
}
fn literal(seed: u8) -> String {
    retired_literal(
        &predecessor_id_bytes(&who(seed)).unwrap(),
        TAIRA_DISCRIMINANT,
    )
    .unwrap()
}
fn escrow() -> AccountId {
    AccountId::protocol(LOCALNET_GAS_CUSTODY, &[b"genesis authority"])
}
fn addresses() -> Addresses {
    BTreeMap::from([
        (literal(1), who(1).account_id().unwrap().to_string()),
        (literal(2), who(2).account_id().unwrap().to_string()),
        (literal(9), escrow().to_string()),
    ])
}
fn definition() -> AssetDefinitionId {
    let mut uuid = [3; 16];
    uuid[6] = 0x43;
    uuid[8] = 0x83;
    AssetDefinitionId::from_uuid_bytes(uuid).unwrap()
}
fn asset() -> OldAsset {
    OldAsset {
        account: who(9),
        definition: definition(),
        scope: AssetBalanceScope::Global,
    }
}

struct Source {
    shares: Vec<OldShare>,
    validators: Vec<Registration>,
    reserves: Vec<(OldAsset, u32)>,
    balance: String,
    /// Registrations of other assets.
    other_assets: usize,
}

const SEATS: [(u32, u8); 4] = [(0, 1), (0, 2), (5, 1), (5, 2)];

fn source() -> Source {
    Source {
        shares: SEATS
            .iter()
            .map(|&(lane, seed)| OldShare {
                lane_id: LaneId::new(lane),
                validator: who(seed),
                staker: who(seed),
                bonded: Quantity::from(7u32),
                pending_unbonds: BTreeMap::new(),
                metadata: Metadata::default(),
            })
            .collect(),
        validators: SEATS
            .iter()
            .map(|&(lane, seed)| Registration {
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
            })
            .collect(),
        reserves: vec![(asset(), 28)],
        balance: "31.5".to_owned(),
        other_assets: 0,
    }
}

fn storage(rows: impl Iterator<Item = (Vec<u8>, Vec<u8>)>) -> Cow<'static, str> {
    let rows: Vec<_> = rows
        .map(|(key, value)| {
            format!(
                r#"{{"key":{{"encoded_hex":"{}"}},"value":{{"encoded_hex":"{}"}}}}"#,
                hex::encode(key),
                hex::encode(value)
            )
        })
        .collect();
    Cow::Owned(format!(r#"{{"revert":[],"blocks":[{}]}}"#, rows.join(",")))
}

impl Source {
    fn derive(&self) -> Checked<(Vec<GenesisSelfStakeV1>, StakeBindingsV1)> {
        self.derive_on(TAIRA_DISCRIMINANT)
    }

    /// Derive on a thread that has entered this network.
    fn derive_on(&self, network: u16) -> Checked<(Vec<GenesisSelfStakeV1>, StakeBindingsV1)> {
        let ids = {
            let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
            addresses()
        };
        let _thread = ChainDiscriminantGuard::enter(network);
        let state = Parts::from([
            (
                "public_lane_stake_shares",
                storage(self.shares.iter().map(|row| {
                    (
                        (row.lane_id, row.validator.clone(), row.staker.clone()).encode(),
                        row.encode(),
                    )
                })),
            ),
            (
                "public_lane_validators",
                storage(
                    self.validators
                        .iter()
                        .map(|row| ((row.lane_id, row.validator.clone()).encode(), row.encode())),
                ),
            ),
            (
                "public_lane_stake_custody",
                storage(SEATS.iter().map(|&(lane, seed)| {
                    (
                        (LaneId::new(lane), who(seed)).encode(),
                        (asset(), Quantity::from(7u32)).encode(),
                    )
                })),
            ),
            (
                "public_lane_stake_reserves",
                storage(
                    self.reserves
                        .iter()
                        .map(|(asset, liable)| (asset.encode(), Quantity::from(*liable).encode())),
                ),
            ),
        ]);
        let id = definition();
        let mut definitions =
            format!(r#""{id}":{{"spec":{{"scale":9}},"balance_scope_policy":"Global"}}"#);
        for index in 0..self.other_assets {
            write!(definitions, r#","other-{index}":{{"spec":{{"scale":0}}}}"#).unwrap();
        }
        let world = Parts::from([
            (
                "parameters",
                Cow::Owned(format!(
                    concat!(
                        r#"{{"revert":null,"blocks":{{"sumeragi":{{}},"custom":{{"sumeragi_npos_parameters":"#,
                        r#"{{"id":"sumeragi_npos_parameters","payload":{{"xor_asset_definition_id":"{}"}}}}}}}}}}"#
                    ),
                    id
                )),
            ),
            (
                "asset_definitions",
                Cow::Owned(format!(r#"{{"revert":{{}},"blocks":{{{definitions}}}}}"#)),
            ),
            (
                "assets",
                Cow::Owned(format!(
                    r#"{{"revert":{{}},"blocks":{{"{id}#{}":"1","{id}#{}":"{}"}}}}"#,
                    literal(1),
                    literal(9),
                    self.balance
                )),
            ),
        ]);
        derive(&state, &world, &ids, (12, [1; 32], [2; 32]))
    }
}

/// The text of an account ID depends on the network that the thread has entered.
#[test]
fn the_stakes_are_read_alike_on_a_thread_of_another_network() {
    let _other = ChainDiscriminantGuard::enter(753);
    let id = who(1).account_id().unwrap();
    let printed = id.to_string();
    let _taira = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    assert_ne!(printed, id.to_string());
    let (principals, bindings) = source().derive_on(753).unwrap();
    assert_eq!(principals.len(), 4);
    assert_eq!(bindings.custody.len(), 4);
}

#[test]
fn every_self_stake_and_the_whole_escrow_balance_come_from_the_state() {
    let (principals, bindings) = source().derive().unwrap();
    assert_eq!(principals.len(), 4);
    for (row, (lane, seed)) in principals.iter().zip(SEATS) {
        assert_eq!(row.principal, Quantity::from(7u32));
        // The rows are ordered by their stored key, so look the seat up.
        assert!(SEATS.contains(&(
            row.lane,
            if row.peer == key(1, Algorithm::BlsNormal) {
                1
            } else {
                2
            }
        )));
        assert!(principals.iter().any(|row| {
            row.lane == lane
                && row.retired == predecessor_id_bytes(&who(seed)).unwrap()
                && row.peer == key(seed, Algorithm::BlsNormal)
        }));
    }
    let held = AssetId::with_scope(definition(), escrow(), AssetBalanceScope::Global);
    assert_eq!(bindings.tip, (12, [1; 32], [2; 32]));
    assert_eq!(bindings.xor_definition, definition());
    assert_eq!(bindings.xor_spec, NumericSpec::fractional(9));
    assert_eq!(bindings.xor_policy, AssetBalancePolicy::Global);
    assert_eq!(
        bindings.reserves,
        BTreeMap::from([(held.clone(), Quantity::from(28u32))])
    );
    // More money may lie on the escrow account than the stakes need.
    assert_eq!(
        bindings.holdings,
        BTreeMap::from([(held.clone(), "31.5".parse().unwrap())])
    );
    for (lane, seed) in SEATS {
        let owner = (lane, who(seed).account_id().unwrap());
        assert_eq!(
            bindings.custody[&owner],
            (held.clone(), Quantity::from(7u32))
        );
        assert_eq!(bindings.validators[&owner].stake_account, owner.1);
        assert_eq!(bindings.validators[&owner].activation_height, 1);
    }
}

/// Every owner of a domain can register assets, so their number must not stop the cut.
#[test]
fn any_number_of_other_assets_may_be_registered() {
    let mut old = source();
    let (_, few) = old.derive().unwrap();
    old.other_assets = 1_100;
    let (principals, many) = old.derive().unwrap();
    assert_eq!(principals.len(), 4);
    assert_eq!(many.xor_spec, few.xor_spec);
    assert_eq!(many.xor_policy, few.xor_policy);
    assert_eq!(many.holdings, few.holdings);
}

#[test]
fn a_stake_that_is_not_the_unchanged_self_stake_refuses_the_cut() {
    let changes: [fn(&mut Source); 6] = [
        |s| s.shares[0].bonded = Quantity::from(8u32),
        |s| s.shares[0].staker = who(2),
        |s| {
            let request_id = Hash::new(b"request");
            let withdrawal = OldWithdrawal {
                request_id,
                amount: Quantity::from(1u32),
                release_at_ms: 1,
                slashable_through_height: 1,
                liability_release_height: 1,
            };
            s.shares[0].pending_unbonds.insert(request_id, withdrawal);
        },
        |s| s.shares.truncate(3),
        |s| s.validators.truncate(3),
        |s| s.validators[0].self_stake = Quantity::from(6u32),
    ];
    for change in changes {
        let mut changed = source();
        change(&mut changed);
        assert_eq!(changed.derive().err(), Some(1722));
    }
}

#[test]
fn the_escrow_needs_its_balance_and_every_account_a_new_id() {
    let mut other = source();
    other.reserves[0].0.account = who(2);
    assert_eq!(other.derive().err(), Some(1724));
    let mut unknown = source();
    unknown.validators[0].validator = who(3);
    unknown.shares[0].validator = who(3);
    unknown.shares[0].staker = who(3);
    assert_eq!(unknown.derive().err(), Some(1098));
}
