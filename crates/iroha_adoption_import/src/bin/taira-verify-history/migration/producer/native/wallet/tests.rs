use super::*;
use iroha_adoption_import::retained_history::{RetainedReceiptV1, RetainedReplayEntryV1};
use iroha_core::kagemusha_wallet_v1::Phase;
use iroha_crypto::{Algorithm, HashOf, MerkleTree, PublicKey};
use iroha_data_model::{
    account::protocol_domains,
    events::{
        EventBox,
        data::{DataEvent, kagemusha::KagemushaLoadCommittedV1},
    },
    kagemusha::{
        KagemushaDevicePublicKeyV1, KagemushaWalletPayoutKeyV1,
        kagemusha_wallet_provider_contract_v1,
    },
};
use std::num::NonZeroU64;

const TRANSACTION: Digest = [3; 32];
const WALLET_ID: Digest = [7; 32];
const REQUEST: Digest = [8; 32];

fn history(rejected: bool, anonymous: bool) -> Vec<u8> {
    let receipts = vec![
        RetainedReceiptV1 {
            entrypoint: [1; 32],
            height: 1,
            position: 0,
            anonymous: false,
            rejected: false,
            input_sha256: [2; 32],
            output_sha256: [3; 32],
        },
        RetainedReceiptV1 {
            entrypoint: TRANSACTION,
            height: 2,
            position: 0,
            anonymous,
            rejected,
            input_sha256: [4; 32],
            output_sha256: [5; 32],
        },
    ];
    let external = receipts
        .iter()
        .filter(|r| !r.anonymous)
        .map(|r| RetainedReplayEntryV1 {
            entrypoint: r.entrypoint,
            height: r.height,
        })
        .collect();
    RetainedHistory::from_target(2, external, receipts)
        .unwrap()
        .to_bytes()
        .unwrap()
}

// Public RFC 8032 verification keys. No signing or private source data.
fn controller(i: usize) -> AccountController {
    let point = hex::decode(
        [
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
        ][i],
    )
    .unwrap();
    AccountController::single(PublicKey::from_bytes(Algorithm::Ed25519, &point).unwrap())
}

fn identity(controller: &AccountController) -> (String, String) {
    let bytes = predecessor_id_bytes(controller).unwrap();
    let old = retired_literal(&bytes, TAIRA_DISCRIMINANT).unwrap();
    let id = controller.account_id().unwrap();
    let new = norito::json::to_value(&id)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    (old, new)
}

fn issue(n: u8) -> Original {
    let point = hex::decode(concat!(
        "04",
        "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
        "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
    ))
    .unwrap();
    let mut uuid = [n; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Original {
        scheme: KagemushaWalletSchemeV1 {
            version: 1,
            network_id: TAIRA_NETWORK_ID_V1,
            scheme_root_key: KagemushaDevicePublicKeyV1::from_sec1_bytes(&point).unwrap(),
            relation_id: [n; 32],
            provider_contract: kagemusha_wallet_provider_contract_v1(),
        },
        asset: KagemushaWalletAssetScopeV1 {
            version: 1,
            asset: AssetDefinitionId::from_uuid_bytes(uuid).unwrap(),
            asset_incarnation: [2 * n + 1; 32],
            scale: 2,
        },
        reserve: controller(usize::from(n - 1)),
        balance_scope: AssetBalanceScope::Global,
    }
}

struct Ledger {
    source: Wallet,
    selected: Wallet,
    expected: Wallet,
    addresses: BTreeMap<String, String>,
    history: Vec<u8>,
}

impl Ledger {
    fn new() -> Self {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let addresses = (0..3).map(|i| identity(&controller(i))).collect();
        let mut original = Custody::default();
        let mut selected = Custody::default();
        let mut complete = Custody::default();
        for n in 1..=2 {
            let row = issue(n);
            let key = Key::from_parts(
                REGISTRATION,
                row.scheme.scheme_id(),
                row.asset.asset_digest(),
                [0; 32],
            );
            let id = row.reserve.account_id().unwrap();
            original.record(key, &row, None).unwrap();
            complete.record(key, &row, Some(&id)).unwrap();
            if n == 1 {
                selected.record(key, &row, Some(&id)).unwrap();
            }
        }
        Self {
            source: original.finish().unwrap(),
            selected: selected.finish().unwrap(),
            expected: complete.finish().unwrap(),
            addresses,
            history: history(false, false),
        }
    }

    fn insert<T: norito::NoritoSerialize>(&mut self, key: Key, value: &T) {
        let bytes = encode(value).unwrap();
        self.source.insert(key, bytes.clone());
        self.expected.insert(key, bytes);
    }

    fn merge(&self) -> Checked<Wallet> {
        merge(
            &self.source,
            Some(&self.selected),
            &self.addresses,
            &self.history,
            [9; 32],
        )
    }

    fn payout(&mut self) -> Key {
        let payout = KagemushaWalletPayoutRecordV1 {
            key: KagemushaWalletPayoutKeyV1::Unload([5; 32]),
            amount: 12,
            source: [6; 32],
            transaction: TRANSACTION,
        };
        let key = payout.key.ledger_key(issue(2).scheme.scheme_id());
        self.insert(key, &payout);
        key
    }

    fn load(&mut self) -> (Key, OriginalIssuance, Key) {
        let second = issue(2);
        let scheme = second.scheme.scheme_id();
        let asset = second.asset.asset_digest();
        let payer = controller(2);
        let body = KagemushaWalletLoadReceiptV1 {
            version: 1,
            scheme_id: scheme,
            wallet_id: WALLET_ID,
            asset_digest: asset,
            amount: 10,
            ordinal: 0,
            request_id: REQUEST,
            online_charge: 0,
            charge_quote: [0; 32],
            transaction_hash: TRANSACTION,
            block_height: 2,
            payer_account_digest: original_digest(&payer).unwrap(),
        };
        let issuance = OriginalIssuance {
            command: OriginalCommand {
                scheme,
                wallet: WALLET_ID,
                asset,
                amount: 10,
                ordinal: 0,
                request_id: REQUEST,
                charge: None,
            },
            payer,
            body,
        };
        let wallet = WalletRecord {
            asset,
            phase: Phase::Active,
            activation: [6; 32],
            next_load: 1,
        };
        self.insert(Key::from_parts(WALLET, scheme, WALLET_ID, [0; 32]), &wallet);
        let key = Key::from_parts(ISSUANCE, scheme, WALLET_ID, REQUEST);
        self.insert(key, &issuance);
        let receipt_digest = issuance.body.receipt_digest().unwrap();
        let event = EventBox::Data(
            DataEvent::KagemushaLoadCommitted(KagemushaLoadCommittedV1 { receipt_digest }).into(),
        );
        let tree: MerkleTree<_> = [HashOf::try_new(&event).unwrap()].into_iter().collect();
        let path = OneEvent {
            height: 2,
            receipt_digest,
            root: tree.root().unwrap(),
            count: NonZeroU64::MIN,
            index: 0,
            depth: 0,
            siblings: [None; 32],
        };
        let path_key = Key::from_parts(
            EVENT_PATH,
            *Hash::new(b"iroha:kagemusha:ordinary-load-event-path:v1\0").as_ref(),
            receipt_digest,
            [0; 32],
        );
        self.insert(path_key, &path);
        (key, issuance, path_key)
    }
}

#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::KagemushaLoadEventPathV1")]
struct OneEvent {
    height: u64,
    receipt_digest: Digest,
    root: HashOf<MerkleTree<EventBox>>,
    count: NonZeroU64,
    index: u32,
    depth: u8,
    siblings: [Option<HashOf<EventBox>>; 32],
}

#[test]
fn includes_unprojected_issue_and_original_payout() {
    let mut ledger = Ledger::new();
    let key = ledger.payout();
    let actual = ledger.merge().unwrap();
    assert_eq!(actual, ledger.expected);
    assert_eq!(actual[&key], ledger.source[&key]);
    assert!(ledger.selected.len() < actual.len());
}

/// The conversion of a seat's own State has no separate export of one issue. It must make the
/// same ledger, and each check on the original rows must still refuse.
#[test]
fn a_ledger_without_a_projection_is_merged_and_checked_alike() {
    let mut ledger = Ledger::new();
    ledger.load();
    let with = ledger.merge().unwrap();
    let alone = |ledger: &Ledger, snapshot| {
        merge(
            &ledger.source,
            None,
            &ledger.addresses,
            &ledger.history,
            snapshot,
        )
    };
    assert_eq!(alone(&ledger, [9; 32]), Ok(with));
    assert_eq!(alone(&ledger, [0; 32]), Err(746));
    let without_accounts = Ledger {
        addresses: BTreeMap::new(),
        ..ledger
    };
    assert!(alone(&without_accounts, [9; 32]).is_err());
}

/// The conversion compares the money of the finished ledger with the source once more.
#[test]
fn a_lost_or_changed_load_or_payout_changes_the_sums() {
    let mut ledger = Ledger::new();
    let (load, _, _) = ledger.load();
    let payout = ledger.payout();
    let merged = ledger.merge().unwrap();
    assert_eq!(verify_sums(&ledger.source, &merged), Ok(()));
    for lost in [load, payout] {
        let mut changed = merged.clone();
        changed.remove(&lost).unwrap();
        assert_eq!(verify_sums(&ledger.source, &changed), Err(1756));
    }
    let mut current: Issuance = decode(&merged[&load], 748).unwrap();
    current.body.amount += 1;
    for (row, code) in [(encode(&current).unwrap(), 1756), (vec![0], 1755)] {
        let mut changed = merged.clone();
        changed.insert(load, row);
        assert_eq!(verify_sums(&ledger.source, &changed), Err(code));
    }
}

#[test]
fn partial_or_changed_selection_and_missing_foreign_index_fail() {
    let mut ledger = Ledger::new();
    let (key, value) = ledger.selected.pop_last().unwrap();
    assert_eq!(ledger.merge(), Err(717));
    ledger.selected.insert(key, encode(&2u64).unwrap());
    assert_eq!(ledger.merge(), Err(717));
    ledger.selected.insert(key, value);
    let other = ledger
        .source
        .keys()
        .find(|k| k.components().0 == DEFINITION && !ledger.selected.contains_key(k))
        .copied()
        .unwrap();
    ledger.source.remove(&other);
    assert_eq!(ledger.merge(), Err(716));
}

/// The payer is controller 2, the reserves are 0 and 1.
#[test]
fn a_load_outlives_its_payer() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    ledger.load();
    let expected = ledger.merge().unwrap();
    let (old, _) = identity(&controller(2));
    // The payer removed its account.
    ledger.addresses.remove(&old);
    assert_eq!(ledger.merge(), Ok(expected.clone()));
    // The payer has another key, and the history of its alias names the account of today.
    ledger
        .addresses
        .insert(old.clone(), identity(&controller(0)).1);
    assert_eq!(ledger.merge(), Ok(expected));
    // No receipt can name an account without a key.
    let protocol = AccountId::protocol(protocol_domains::SCCP_ROUTE_ESCROW, &[b"x"]);
    ledger.addresses.insert(old, protocol.to_string());
    assert_eq!(ledger.merge(), Err(709));
}

#[test]
fn missing_or_redirected_reserves_fail() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut ledger = Ledger::new();
    ledger.load();
    for i in 0..2 {
        let (old, current) = identity(&controller(i));
        ledger.addresses.remove(&old);
        assert_eq!(ledger.merge(), Err(709));
        ledger
            .addresses
            .insert(old.clone(), identity(&controller((i + 1) % 3)).1);
        assert_eq!(ledger.merge(), Err(709));
        ledger.addresses.insert(old, current);
    }
}

#[test]
fn authentic_issuance_still_requires_current_complete_core_admission() {
    let mut ledger = Ledger::new();
    let (id, source, path) = ledger.load();
    let payout = ledger.payout();
    assert!(encoding::wallet_generation(&ledger.expected).is_err());
    let result = ledger.merge().unwrap();
    encoding::wallet_generation(&result).unwrap();
    assert_eq!(result.len(), ledger.source.len() + 1);
    assert_eq!(result[&path], ledger.source[&path]);
    assert_eq!(result[&payout], ledger.source[&payout]);
    let load: Issuance = decode(&result[&id], 748).unwrap();
    assert_eq!(load.body, source.body);
    assert_eq!(load.payer, source.payer.account_id().unwrap());
    assert_ne!(result[&id], ledger.source[&id]);
    let (opening, evidence) = source
        .opening(&id, &ledger.source[&id], &load, [9; 32], 2)
        .unwrap();
    assert_eq!(result[&opening], evidence);
    for key in [id, path, opening] {
        let mut missing = result.clone();
        missing.remove(&key);
        assert!(encoding::wallet_generation(&missing).is_err());
    }
}

#[test]
fn refuse_preexisting_opening_empty_origin_or_redirected_native_identity() {
    let mut ledger = Ledger::new();
    let (id, _, _) = ledger.load();
    let (_, scheme, wallet, request) = id.components();
    let evidence = Key::from_parts(ADOPTED_OPENING, scheme, wallet, request);
    assert_eq!(
        merge(
            &ledger.source,
            Some(&ledger.selected),
            &ledger.addresses,
            &ledger.history,
            [0; 32]
        ),
        Err(746)
    );
    let mut generated = ledger.merge().unwrap();
    let mut load: Issuance = decode(&generated[&id], 748).unwrap();
    load.payer = controller(0).account_id().unwrap();
    generated.insert(id, encode(&load).unwrap());
    assert!(encoding::wallet_generation(&generated).is_err());
    ledger.source.insert(evidence, generated[&evidence].clone());
    assert_eq!(ledger.merge(), Err(745));
}

#[test]
fn substituted_load_and_missing_or_forged_event_path_fail() {
    let mut ledger = Ledger::new();
    let (key, mut load, proof) = ledger.load();
    load.command.amount += 1;
    ledger.insert(key, &load);
    assert_eq!(ledger.merge(), Err(725));
    load.command.amount -= 1;
    load.payer = controller(0);
    ledger.insert(key, &load);
    assert_eq!(ledger.merge(), Err(726));
    load.payer = controller(2);
    load.body.block_height += 1;
    ledger.insert(key, &load);
    assert_eq!(ledger.merge(), Err(727));
    load.body.block_height -= 1;
    ledger.insert(key, &load);
    let mut bytes = ledger.source.remove(&proof).unwrap();
    assert_eq!(ledger.merge(), Err(742));
    bytes.push(0);
    ledger.source.insert(proof, bytes);
    assert_eq!(ledger.merge(), Err(815));
}

#[test]
fn missing_receipt_and_extra_history_fail() {
    let mut ledger = Ledger::new();
    let (key, _, proof) = ledger.load();
    ledger.source.remove(&key);
    assert_eq!(ledger.merge(), Err(743));
    ledger.source.remove(&proof);
    assert_eq!(ledger.merge(), Err(743));
}

#[test]
fn payout_must_name_a_successful_external_transaction() {
    let mut ledger = Ledger::new();
    let key = ledger.payout();
    ledger.history = history(true, false);
    assert_eq!(ledger.merge(), Err(723));
    ledger.history = history(false, true);
    assert_eq!(ledger.merge(), Err(723));
    ledger.history = history(false, false);
    let mut payout: KagemushaWalletPayoutRecordV1 = decode(&ledger.source[&key], 733).unwrap();
    payout.transaction = [9; 32];
    ledger.insert(key, &payout);
    assert_eq!(ledger.merge(), Err(722));
    ledger.history.push(0);
    assert_eq!(ledger.merge(), Err(744));
}
