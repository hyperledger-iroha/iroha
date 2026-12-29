//! One old State and its converted State, written row by row. No converter made either of them.
//!
//! They hold every table that the comparison reads, and nothing else. No command can use them.

use super::{
    super::{
        TAIRA_DISCRIMINANT, genesis_escrow_seed,
        reconstruct::encode_wallet,
        wallet::{OriginalCharge, OriginalCommand, OriginalIssuance},
    },
    CITIZENS, CUSTODY, DOMAINS, LOAD, MEMBERS, OFFLINE, PERMISSIONS, Parts, RESERVES, ROLES,
    SHARES, VALIDATORS,
    old_stakes::{ELECTIONS, HOSTS, OldAsset, OldShare, OldValidator},
    parts,
    stake_acts::joined,
    work_acts::no_trigger,
};
use iroha_adoption_import::{
    PredecessorDerivation, predecessor::predecessor_id_bytes, retired_controller, retired_literal,
    transition_consensus::SeatObligations,
};
use iroha_core::kagemusha_wallet_v1::{Issuance, LoadCharge, LoadCommand};
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::{
    Registrable,
    account::{
        AccountController, AccountDetails, AccountId, MultisigMember, MultisigPolicy,
        address::ChainDiscriminantGuard, protocol_domains::LOCALNET_GAS_CUSTODY,
        rekey::AccountAlias,
    },
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetId},
    isi::kagemusha_wallet::KagemushaWalletLoadReceiptV1,
    kagemusha::{
        KagemushaDeviceSignatureV1, KagemushaWalletChargeKindV1, KagemushaWalletChargeQuoteBodyV1,
        KagemushaWalletChargeQuoteV1, KagemushaWalletLedgerKeyV1, KagemushaWalletPayoutKeyV1,
        KagemushaWalletPayoutRecordV1,
    },
    nexus::{PublicLaneStakeShare, PublicLaneValidatorRecord, PublicLaneValidatorStatus},
    sccp::escrow::sccp_taira_xor_asset_definition_id,
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::{
    codec::Encode,
    json::{self, Map, Value},
};
use std::collections::BTreeMap;

/// Accounts 1 to 4 own the stakes. Account 5 has a multisig controller and an alias. Block A
/// registered account 6. Account 9 has no key and holds the stakes in escrow.
const ACCOUNTS: [u8; 7] = [1, 2, 3, 4, 5, 6, ESCROW];
const ESCROW: u8 = 9;
/// Nobody registered this account, but a permission names it.
const UNKNOWN: u8 = 8;
/// Each of the four seats has its own stake in both lanes.
const LANES: [u32; 2] = [0, 2];
const STAKE: u32 = 7;

/// An old State and its converted State that `compare` accepts.
pub(in crate::migration) struct Pair {
    /// The old State, one JSON text.
    pub(in crate::migration) source: String,
    /// The converted State.
    pub(in crate::migration) target: String,
    pub(in crate::migration) required: SeatObligations,
    pub(in crate::migration) npos: Vec<u8>,
}

fn key(seed: u8, algorithm: Algorithm) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], algorithm)
        .public_key()
        .clone()
}

fn who(seed: u8) -> AccountController {
    match seed {
        ESCROW => {
            let key = PredecessorDerivation::NonSigningKey(vec![genesis_escrow_seed().unwrap()]);
            retired_controller(&key.retired_id(LOCALNET_GAS_CUSTODY)).unwrap()
        }
        5 => {
            let members =
                [15, 16].map(|seed| MultisigMember::new(key(seed, Algorithm::Ed25519), 1).unwrap());
            AccountController::multisig(MultisigPolicy::new(2, members.to_vec()).unwrap())
        }
        _ => AccountController::single(key(seed, Algorithm::Ed25519)),
    }
}

/// The address of an account in the old State.
pub(super) fn old(seed: u8) -> String {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let retired = predecessor_id_bytes(&who(seed)).unwrap();
    retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap()
}

fn id(seed: u8) -> AccountId {
    if seed == ESCROW {
        return AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&genesis_escrow_seed().unwrap()]);
    }
    who(seed).account_id().unwrap()
}

/// The ID of an account in the converted State.
pub(super) fn new(seed: u8) -> String {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    id(seed).to_string()
}

fn value(text: &str) -> Value {
    json::from_str(text).unwrap()
}

fn rows<const N: usize>(rows: [(String, Value); N]) -> String {
    json::to_json(&Value::Object(Map::from(rows))).unwrap()
}

fn table(revert: &str, blocks: &str) -> String {
    format!(r#"{{"revert":{revert},"blocks":{blocks}}}"#)
}

/// The offline ledger with one payout of this amount. It names no account.
pub(super) fn payout(amount: u128) -> String {
    let record = KagemushaWalletPayoutRecordV1 {
        key: KagemushaWalletPayoutKeyV1::Unload([5; 32]),
        amount,
        source: [6; 32],
        transaction: [7; 32],
    };
    let row = norito::encode_canonical(&record).unwrap();
    encode_wallet(&BTreeMap::from([(record.key.ledger_key([8; 32]), row)])).unwrap()
}

/// The offline ledger with one load. Nothing in it is signed.
fn load<T: norito::NoritoSerialize>(row: &T) -> String {
    let key = KagemushaWalletLedgerKeyV1::from_parts(LOAD, [8; 32], [9; 32], [10; 32]);
    encode_wallet(&BTreeMap::from([(
        key,
        norito::encode_canonical(row).unwrap(),
    )]))
    .unwrap()
}

fn quote() -> KagemushaWalletChargeQuoteV1 {
    let mut signature = [0; 64];
    signature[31] = 1;
    signature[63] = 1;
    KagemushaWalletChargeQuoteV1 {
        body: KagemushaWalletChargeQuoteBodyV1 {
            version: 1,
            scheme_id: [8; 32],
            asset_digest: [11; 32],
            wallet_id: [9; 32],
            kind: KagemushaWalletChargeKindV1::Load,
            ordinal: 0,
            net_amount: 20,
            online_charge: 1,
            beneficiary_account_digest: [12; 32],
            issued_at_ms: 1,
            signer_certificate: [13; 32],
        },
        signature: KagemushaDeviceSignatureV1::from_raw_bytes(&signature).unwrap(),
    }
}

fn receipt() -> KagemushaWalletLoadReceiptV1 {
    KagemushaWalletLoadReceiptV1 {
        version: 1,
        scheme_id: [8; 32],
        wallet_id: [9; 32],
        asset_digest: [11; 32],
        amount: 20,
        ordinal: 0,
        request_id: [10; 32],
        online_charge: 1,
        charge_quote: quote().charge_quote_digest(),
        transaction_hash: [3; 32],
        block_height: 2,
        payer_account_digest: [6; 32],
    }
}

/// A ledger of the old release with one load.
pub(super) fn old_load(payer: u8, beneficiary: u8) -> String {
    load(&OriginalIssuance {
        command: OriginalCommand {
            scheme: [8; 32],
            wallet: [9; 32],
            asset: [11; 32],
            ordinal: 0,
            request_id: [10; 32],
            amount: 20,
            charge: Some(OriginalCharge {
                quote: quote(),
                beneficiary: who(beneficiary),
            }),
        },
        payer: who(payer),
        body: receipt(),
    })
}

/// The same load as this release stores it.
pub(super) fn new_load(payer: u8, beneficiary: u8) -> String {
    load(&Issuance {
        command: LoadCommand {
            scheme: [8; 32],
            wallet: [9; 32],
            asset: [11; 32],
            ordinal: 0,
            request_id: [10; 32],
            amount: 20,
            charge: Some(LoadCharge {
                quote: quote(),
                beneficiary: id(beneficiary),
            }),
        },
        payer: id(payer),
        body: receipt(),
    })
}

fn definition(owner: &str, supply: &str) -> Value {
    let id = sccp_taira_xor_asset_definition_id();
    let definition =
        AssetDefinition::numeric(id, "coin", AssetBalancePolicy::Global, None).build(&self::id(1));
    let mut definition = json::to_value(&definition).unwrap();
    let Value::Object(fields) = &mut definition else {
        panic!("a definition is an object")
    };
    for (name, text) in [("owned_by", owner), ("total_quantity", supply)] {
        fields.insert(name.to_owned(), Value::String(text.to_owned()));
    }
    definition
}

/// The tables that both States have, with the account IDs of one of them.
fn world(id: fn(u8) -> String) -> BTreeMap<&'static str, String> {
    let alias = r#"{"label":"driver","domain":null,"dataspace":1}"#;
    let label: AccountAlias = json::from_str(alias).unwrap();
    let details = |label| {
        let details = AccountDetails::new(Metadata::default(), label, None, Vec::new());
        json::to_value(&details).unwrap()
    };
    let accounts = ACCOUNTS.map(|n| (id(n), details((n == 5).then(|| label.clone()))));
    let coin = sccp_taira_xor_asset_definition_id();
    let balance = |n: u8, amount: &str| (format!("{coin}#{}", id(n)), value(amount));
    let supply = |amount: &str| rows([(coin.to_string(), definition(&id(1), amount))]);

    // The name of the trigger and of one role look like an address. Both stay as they are.
    let keeper = format!("keeper-{}", old(1));
    let burn = format!(
        r#"{{"name":"CanBurnAsset","payload":{{"asset":"{coin}#{}"}}}}"#,
        id(5)
    );
    let mint = format!(
        r#"{{"name":"CanMintAssetToAccount","payload":{{"account":"{}"}}}}"#,
        id(UNKNOWN)
    );
    let trigger = format!(
        r#"{{"name":"CanExecuteTrigger","payload":{{"trigger":"{}"}}}}"#,
        old(1)
    );
    let register = format!(
        r#"{{"name":"CanRegisterTrigger","payload":{{"authority":"{}"}}}}"#,
        id(5)
    );
    let role = |name: &str, permissions: &str| {
        let role = format!(r#"{{"id":"{name}","permissions":[{permissions}]}}"#);
        (name.to_owned(), value(&role))
    };
    BTreeMap::from([
        (
            "accounts",
            table(&rows([(id(6), Value::Null)]), &rows(accounts)),
        ),
        (
            "account_aliases",
            table("{}", &rows([(alias.to_owned(), Value::String(id(5)))])),
        ),
        (
            "asset_definitions",
            table(
                &format!(
                    r#"{{"{coin}":{{"value":{}}}}}"#,
                    json::to_json(&definition(&id(1), "66.5")).unwrap()
                ),
                &supply("67.5"),
            ),
        ),
        (
            "assets",
            table(
                &rows([balance(1, r#"{"value":"6"}"#)]),
                &rows([
                    balance(1, r#""7""#),
                    balance(5, r#""4.5""#),
                    balance(ESCROW, r#""56""#),
                ]),
            ),
        ),
        (
            PERMISSIONS,
            table(
                &rows([
                    (id(1), value(&format!(r#"{{"value":[{burn}]}}"#))),
                    (id(5), Value::Null),
                ]),
                &rows([
                    (id(1), value(&format!("[{burn},{mint}]"))),
                    (id(5), value(&format!("[{trigger}]"))),
                ]),
            ),
        ),
        (
            ROLES,
            table("{}", &rows([role("auditor", ""), role(&keeper, &register)])),
        ),
        (
            MEMBERS,
            table(
                &rows([(format!("{}|{keeper}", id(5)), Value::Null)]),
                &rows([
                    (format!("{}|auditor", id(1)), Value::Null),
                    (format!("{}|{keeper}", id(5)), Value::Null),
                ]),
            ),
        ),
        (DOMAINS, domains(&id(1), &id(5))),
        (CITIZENS, citizens(&id(2))),
        (OFFLINE, payout(12)),
    ])
}

/// One domain. Block A gave it from `before` to `owner`.
fn domains(owner: &str, before: &str) -> String {
    let name = "branch.bank";
    let row =
        |owner| format!(r#"{{"id":"{name}","logo":null,"metadata":{{}},"owned_by":"{owner}"}}"#);
    table(
        &format!(r#"{{"{name}":{{"value":{}}}}}"#, row(before)),
        &format!(r#"{{"{name}":{}}}"#, row(owner)),
    )
}

/// One citizen with its bond.
fn citizens(owner: &str) -> String {
    let bond = r#""amount":"1000000","bonded_height":1"#;
    let row = format!(r#"{{"{owner}":{{"owner":"{owner}",{bond}}}}}"#);
    table("{}", &row)
}

/// The history of the alias. The old release also stores the signers of its accounts.
fn history(id: fn(u8) -> String, signers: &str) -> String {
    let alias = r#"{"label":"driver","domain":null,"dataspace":1}"#;
    let record = format!(
        r#"{{"label":{alias},"active_account_id":"{}","previous_account_ids":[],{signers}"transition_provenance":[]}}"#,
        id(5)
    );
    table("{}", &rows([(alias.to_owned(), value(&record))]))
}

fn stored(rows: &[(Vec<u8>, Vec<u8>)]) -> String {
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
    table("[]", &format!("[{}]", rows.join(",")))
}

fn state(world: &BTreeMap<&'static str, String>, stakes: [(&str, String); 4]) -> String {
    let member = |name: &str, text: &str| format!(r#""{name}":{text}"#);
    let world: Vec<_> = world
        .iter()
        .map(|(name, text)| member(name, text))
        .collect();
    let stakes = stakes.map(|(name, text)| member(name, &text));
    let (world, stakes) = (world.join(","), stakes.join(","));
    format!(r#"{{"world":{{{world}}},{stakes}}}"#)
}

/// Lane, owner and peer of one stake.
type Seat = (LaneId, u8, PeerId);

fn seats(required: &SeatObligations) -> Vec<Seat> {
    assert_eq!(
        required.live.len(),
        4,
        "the original network has four seats"
    );
    LANES
        .iter()
        .flat_map(|lane| {
            let lane = LaneId::new(*lane);
            let owners = required.live.keys().zip(1..);
            owners.map(move |(peer, owner)| (lane, owner, PeerId::new(peer.clone())))
        })
        .collect()
}

fn each(seats: &[Seat], row: impl Fn(&Seat) -> (Vec<u8>, Vec<u8>)) -> String {
    stored(&seats.iter().map(row).collect::<Vec<_>>())
}

fn old_stakes(seats: &[Seat]) -> [(&'static str, String); 4] {
    let escrow = OldAsset {
        account: who(ESCROW),
        definition: sccp_taira_xor_asset_definition_id(),
        scope: AssetBalanceScope::Global,
    };
    let stake = Quantity::from(STAKE);
    let validators = each(seats, |(lane, owner, peer)| {
        let record = OldValidator {
            lane_id: *lane,
            validator: who(*owner),
            peer_id: peer.clone(),
            stake_account: who(*owner),
            total_stake: stake.clone(),
            self_stake: stake.clone(),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_height: 1,
            election_exit_height: None,
            deactivation_height: None,
        };
        ((*lane, who(*owner)).encode(), record.encode())
    });
    let shares = each(seats, |(lane, owner, _)| {
        let share = OldShare {
            lane_id: *lane,
            validator: who(*owner),
            staker: who(*owner),
            bonded: stake.clone(),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        };
        ((*lane, who(*owner), who(*owner)).encode(), share.encode())
    });
    let custody = each(seats, |(lane, owner, _)| {
        let held = (escrow.clone(), stake.clone());
        ((*lane, who(*owner)).encode(), held.encode())
    });
    let reserves = stored(&[(escrow.encode(), Quantity::from(8 * STAKE).encode())]);
    [
        (VALIDATORS, validators),
        (SHARES, shares),
        (CUSTODY, custody),
        (RESERVES, reserves),
    ]
}

fn new_stakes(seats: &[Seat]) -> [(&'static str, String); 4] {
    let escrow = AssetId::new(sccp_taira_xor_asset_definition_id(), id(ESCROW));
    let stake = Quantity::from(STAKE);
    let validators = each(seats, |(lane, owner, peer)| {
        let record = PublicLaneValidatorRecord {
            lane_id: *lane,
            validator: id(*owner),
            peer_id: peer.clone(),
            stake_account: id(*owner),
            total_stake: stake.clone(),
            self_stake: stake.clone(),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_height: 1,
            election_exit_height: None,
            deactivation_height: None,
        };
        ((*lane, id(*owner)).encode(), record.encode())
    });
    let shares = each(seats, |(lane, owner, _)| {
        let share = PublicLaneStakeShare {
            lane_id: *lane,
            validator: id(*owner),
            staker: id(*owner),
            bonded: stake.clone(),
            // The whole stake is liable since the genesis.
            lots: BTreeMap::from([(1, stake.clone())]),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        };
        ((*lane, id(*owner), id(*owner)).encode(), share.encode())
    });
    let custody = each(seats, |(lane, owner, _)| {
        let held = (escrow.clone(), stake.clone());
        ((*lane, id(*owner)).encode(), held.encode())
    });
    let reserves = stored(&[(escrow.encode(), Quantity::from(8 * STAKE).encode())]);
    [
        (VALIDATORS, validators),
        (SHARES, shares),
        (CUSTODY, custody),
        (RESERVES, reserves),
    ]
}

/// The registries of the four peers. Both releases store them with the same text. The members of
/// a key are not in the order of the alphabet.
fn peers(required: &SeatObligations) -> [(&'static str, String); 3] {
    let quoted = |peer: &PublicKey| format!(r#""{peer}""#);
    let list: Vec<_> = required.live.keys().map(quoted).collect();
    let keys = required.live.keys().enumerate().map(|(seat, peer)| {
        let id = format!(r#"{{"role":"Validator","name":"seat-{seat}"}}"#);
        let row = format!(r#""Validator:seat-{seat}":{{"id":{id},"public_key":"{peer}"}}"#);
        (row, format!(r#""{peer}":[{id}]"#))
    });
    let (keys, index): (Vec<_>, Vec<_>) = keys.unzip();
    let rows = |rows: Vec<String>| table("{}", &format!("{{{}}}", rows.join(",")));
    [
        ("peers", table("null", &format!("[{}]", list.join(",")))),
        ("consensus_keys", rows(keys)),
        ("consensus_keys_by_pk", rows(index)),
    ]
}

/// Tables with rows that any account can leave behind. The pair has no such row.
/// [`super::open_acts`] adds one of every kind.
const OPEN: [&str; 40] = [
    "asset_escrows",
    "bond_entitlements",
    "bonds",
    "contract_code_upload_chunks",
    "contract_code_uploads",
    "game_sessions",
    "identifier_claims",
    "identifier_policies",
    "ministry_agenda_proposals",
    "musubi_pin_outbox_high_waters",
    "nft_custody_records",
    "nfts",
    "ram_lfe_program_policies",
    "repo_agreements",
    "rwas",
    "settlement_receipts",
    "smart_contract_state",
    "vpn_leases",
    // Rows of the network itself and of its validators.
    ELECTIONS,
    HOSTS,
    // Guardians, storage providers and sponsors. [`super::office_acts`] adds one row of each.
    "account_recovery_policies",
    "account_recovery_requests",
    "asset_metadata",
    "capacity_declarations",
    "fee_sponsor_budget_counters",
    "fee_sponsor_enrollments",
    "fee_sponsor_program_revisions",
    "fee_sponsor_programs",
    "fee_sponsor_vaults",
    "pin_manifests",
    "provider_ingest_completion_authorities",
    "provider_owners",
    "replication_orders",
    "tx_sequences",
    // The work of Parliament and the programs. [`super::work_acts`] adds rows to them.
    "contract_code",
    "contract_manifests",
    "parliament_anonymous_attempts",
    "parliament_anonymous_boards",
    "parliament_anonymous_due",
    "parliament_anonymous_registrations",
];

/// Two States of four synthetic seats, and other bytes in the place of the consensus records.
pub(in crate::migration) fn pair() -> Pair {
    let bare = bare();
    let filled = |state: &str| {
        let mut members = parts(state).unwrap();
        let text = members.remove("world").unwrap();
        let mut world = parts(&text).unwrap();
        for name in OPEN {
            world
                .entry(name)
                .or_insert_with(|| table("{}", "{}").into());
        }
        let world = joined(&world);
        members.insert("world", world.into());
        joined(&members)
    };
    Pair {
        source: filled(&bare.source),
        target: filled(&bare.target),
        ..bare
    }
}

/// The same States without most of the tables in [`OPEN`]. [`compare`](super::compare) refuses
/// them.
pub(in crate::migration) fn bare() -> Pair {
    let live: BTreeMap<_, _> = (1..=4)
        .map(|seed| (key(seed, Algorithm::BlsNormal), 100))
        .collect();
    let required = SeatObligations {
        historical: live.clone(),
        live,
    };
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let seats = seats(&required);

    let mut source = world(old);
    let signers = r#""active_signatory":null,"previous_signatories":[],"#;
    source.insert("account_rekey_records", history(old, signers));
    // The importer reads these tables to find every account.
    for name in [
        "account_recovery_policies",
        "account_recovery_requests",
        "contract_subject_bindings",
        "asset_metadata",
        "asset_escrows",
        "vpn_leases",
        "bonds",
        "nft_custody_records",
        "game_sessions",
    ] {
        source.insert(name, table("{}", "{}"));
    }
    source.insert("parameters", table("null", "{}"));
    source.extend(peers(&required));

    let mut target = world(new);
    target.insert("account_rekey_records", history(new, ""));
    target.extend(peers(&required));
    // The triggers tell which permissions ended, so both States have these tables here.
    for world in [&mut source, &mut target] {
        world.insert("triggers", no_trigger());
        for name in ["contract_instances", "contract_subject_bindings"] {
            world.insert(name, table("{}", "{}"));
        }
    }
    let controllers = [1, 2, 3, 4, 5, 6].map(|n| (new(n), json::to_value(&who(n)).unwrap()));
    target.insert(
        "account_controllers",
        table(&rows([(new(6), Value::Null)]), &rows(controllers)),
    );
    Pair {
        source: state(&source, old_stakes(&seats)),
        target: state(&target, new_stakes(&seats)),
        required,
        npos: vec![3; 16],
    }
}
