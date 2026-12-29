//! A small source State of the old release with open offline money, for tests.
//!
//! It is compiled only under `cfg(test)`. `taira-verify-history` and `taira-cut-run` include
//! the same module tree, so the tests of both reach it as
//! `crate::migration::offline_money::fixture`. No key here belongs to a live network.

use super::*;
use iroha_adoption_import::taira_cut::{
    CarriedState, Choices, ReservationTable, SignedList, SourceCut,
    lanes::{self, Lane, LaneEpoch, LanePoint, LaneState, Unexecuted},
};
use iroha_crypto::{Algorithm, KeyPair, PublicKey, Signature};
use iroha_data_model::{
    asset::AssetDefinitionId,
    kagemusha::{
        KagemushaDevicePublicKeyV1, KagemushaWalletPayoutKeyV1,
        kagemusha_wallet_provider_contract_v1,
    },
    sumeragi_finality::{
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
    },
};

/// Digest of a scheme and digest of its asset scope.
pub(crate) type Place = (Digest, Digest);

// A public RFC 8032 verification key. No signing key and no private source data.
pub(super) fn controller() -> AccountController {
    let point = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    let key = PublicKey::from_bytes(Algorithm::Ed25519, &hex::decode(point).unwrap()).unwrap();
    AccountController::single(key)
}

pub(super) fn registration(scheme: u8, asset: u8) -> Registration {
    let point = hex::decode(concat!(
        "04",
        "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
        "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
    ))
    .unwrap();
    let mut uuid = [asset; 16];
    uuid[6] = 0x40;
    uuid[8] = 0x80;
    Registration {
        scheme: KagemushaWalletSchemeV1 {
            version: 1,
            network_id: TAIRA_NETWORK_ID_V1,
            scheme_root_key: KagemushaDevicePublicKeyV1::from_sec1_bytes(&point).unwrap(),
            relation_id: [scheme; 32],
            provider_contract: kagemusha_wallet_provider_contract_v1(),
        },
        asset: KagemushaWalletAssetScopeV1 {
            version: 1,
            asset: AssetDefinitionId::from_uuid_bytes(uuid).unwrap(),
            asset_incarnation: [2 * asset + 1; 32],
            scale: 2,
        },
        reserve: controller(),
        balance_scope: AssetBalanceScope::Global,
    }
}

/// The three tables of a small World of the old release.
#[derive(Default)]
pub(crate) struct World {
    pub(super) ledger: BTreeMap<String, Vec<u8>>,
    pub(super) assets: BTreeMap<String, String>,
    pub(super) definitions: BTreeMap<String, BTreeMap<String, String>>,
    requests: u8,
}

impl World {
    pub(super) fn insert<T: norito::NoritoSerialize>(&mut self, key: Key, row: &T) {
        let mut quoted = String::new();
        key.encode_json_key(&mut quoted);
        let text = json::from_str::<String>(&quoted).unwrap();
        self.ledger
            .insert(text, norito::encode_canonical(row).unwrap());
    }

    /// Register one asset of one scheme. Both have 2 decimals.
    pub(crate) fn register(&mut self, scheme: u8, asset: u8, name: &str) -> Place {
        self.enter(&registration(scheme, asset), name)
    }

    pub(super) fn enter(&mut self, row: &Registration, name: &str) -> Place {
        let place = (row.scheme.scheme_id(), row.asset.asset_digest());
        self.insert(
            Key::from_parts(REGISTRATION, place.0, place.1, [0; 32]),
            row,
        );
        self.definitions.insert(
            row.asset.asset.to_string(),
            BTreeMap::from([("name".to_owned(), name.to_owned())]),
        );
        place
    }

    /// Set what the reserve account of a registration holds.
    pub(crate) fn reserve(&mut self, scheme: u8, asset: u8, amount: &str) {
        self.reserve_in(scheme, asset, "", amount);
    }

    /// The same for one balance bucket. `bucket` is the end of the stored key.
    pub(super) fn reserve_in(&mut self, scheme: u8, asset: u8, bucket: &str, amount: &str) {
        let row = registration(scheme, asset);
        let id = predecessor_id_bytes(&row.reserve).unwrap();
        let account = retired_literal(&id, TAIRA_DISCRIMINANT).unwrap();
        self.assets.insert(
            format!("{}#{account}{bucket}", row.asset.asset),
            amount.to_owned(),
        );
    }

    pub(super) fn load(&mut self, (scheme, asset): Place, wallet: u8, amount: u128) -> Load {
        self.requests += 1;
        let request = [self.requests; 32];
        let load = Load {
            command: Command {
                scheme,
                wallet: [wallet; 32],
                asset,
                ordinal: 0,
                request_id: request,
                amount,
                charge: None,
            },
            payer: controller(),
            body: KagemushaWalletLoadReceiptV1 {
                version: 1,
                scheme_id: scheme,
                wallet_id: [wallet; 32],
                asset_digest: asset,
                amount,
                ordinal: 0,
                request_id: request,
                online_charge: 7,
                charge_quote: [4; 32],
                transaction_hash: [3; 32],
                block_height: 2,
                payer_account_digest: [6; 32],
            },
        };
        self.insert(
            Key::from_parts(ISSUANCE, scheme, [wallet; 32], request),
            &load,
        );
        load
    }

    pub(super) fn pay(
        &mut self,
        (scheme, _): Place,
        key: KagemushaWalletPayoutKeyV1,
        amount: u128,
    ) {
        let payout = KagemushaWalletPayoutRecordV1 {
            key,
            source: [6; 32],
            amount,
            transaction: [3; 32],
        };
        self.insert(key.ledger_key(scheme), &payout);
    }

    /// Withdraw to the ledger. The caller sets the new balance of the reserve.
    pub(crate) fn unload(&mut self, place: Place, amount: u128) {
        self.requests += 1;
        let key = KagemushaWalletPayoutKeyV1::Unload([self.requests; 32]);
        self.pay(place, key, amount);
    }

    /// The members of the World as the snapshot spells them.
    pub(crate) fn members(&self) -> BTreeMap<&'static str, Cow<'static, str>> {
        let table = |rows: String| Cow::Owned(format!("{{\"revert\":{{}},\"blocks\":{rows}}}"));
        BTreeMap::from([
            (
                "kagemusha_wallet_ledger",
                table(json::to_json(&self.ledger).unwrap()),
            ),
            ("assets", table(json::to_json(&self.assets).unwrap())),
            (
                "asset_definitions",
                table(json::to_json(&self.definitions).unwrap()),
            ),
        ])
    }

    /// A source snapshot at height 7 that holds only the tables of this check.
    pub(crate) fn snapshot(&self) -> Vec<u8> {
        let members: Vec<_> = self
            .members()
            .iter()
            .map(|(name, table)| format!("\"{name}\":{table}"))
            .collect();
        format!(
            "{{\"native_execution_tip\":{{\"revert\":null,\"blocks\":{{\"height\":7}}}},\"world\":{{{}}}}}",
            members.join(",")
        )
        .into_bytes()
    }
}

/// Two schemes as on Taira at 22,508: 52.12 of one asset and 1 of the other are open.
pub(crate) fn open_world() -> (World, Place, Place) {
    let mut world = World::default();
    let kina = world.register(1, 1, "Kina");
    let shekel = world.register(2, 2, "DS");
    world.load(kina, 1, 6_000);
    world.load(kina, 1, 1);
    world.load(kina, 2, 4_000);
    world.unload(kina, 4_789);
    world.load(shekel, 3, 100);
    world.reserve(1, 1, "52.12");
    world.reserve(2, 2, "1");
    (world, kina, shekel)
}

/// The same two schemes after every holder has withdrawn.
pub(crate) fn settled_world() -> World {
    let (mut world, kina, shekel) = open_world();
    world.unload(kina, 5_212);
    world.unload(shekel, 100);
    world.reserve(1, 1, "0");
    world.reserve(2, 2, "0");
    world
}

pub(crate) fn remainder((scheme, asset): Place, units: u128) -> Remainder {
    Remainder {
        scheme,
        asset,
        units,
    }
}

pub(crate) fn list(mut rows: Vec<Remainder>) -> Vec<Remainder> {
    rows.sort_by_key(|row| (row.scheme, row.asset));
    rows
}

/// The rows that accept exactly what is open in [`open_world`].
pub(crate) fn exact() -> Vec<Remainder> {
    let (_, kina, shekel) = open_world();
    list(vec![remainder(kina, 5_212), remainder(shekel, 100)])
}

/// The content of [`RECORD`] for these rows.
pub(crate) fn file(rows: &[Remainder]) -> String {
    rows.iter().map(|row| spelled(row) + "\n").collect()
}

/// Choices of four synthetic validators for this source snapshot, with these accepted rows.
/// Every other value is a placeholder that passes the rules of the choices.
pub(crate) fn signed(snapshot: &[u8], accepted: Vec<Remainder>) -> SignedChoices {
    let keys: [KeyPair; 4] =
        std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::BlsNormal));
    let tip = LanePoint {
        height: 9,
        block: [31; 32],
        result: [32; 32],
    };
    let lanes = vec![Lane {
        lane: 5,
        dataspace: 105,
        incarnation: [33; 32],
        instance: [34; 32],
        committee: [35; 32],
        epoch: LaneEpoch {
            epoch: 0,
            context: [36; 32],
        },
        state: LaneState::Active,
        frames: 9,
        tip: tip.clone(),
        cursor: Some(tip),
        last_merge: 0,
        unexecuted: Unexecuted {
            count: 0,
            sha256: hash(&[]),
        },
    }];
    let height = FOUNDATION_HEIGHT + 1;
    let choices = Choices {
        source: SourceCut {
            network: TAIRA_NETWORK_ID_V1,
            foundation_height: FOUNDATION_HEIGHT,
            foundation_block: FOUNDATION_BLOCK,
            height,
            block: [1; 32],
            result: [2; 32],
            consensus: [3; 32],
            execution_world: [4; 32],
            post_state: [5; 32],
            snapshot_sha256: hash(snapshot),
            npos_sha256: [7; 32],
            history: [[8; 32], [9; 32], [10; 32], [11; 32]],
            committee: keys.each_ref().map(|key| key.public_key().clone()),
        },
        chain: TAIRA_CHAIN_ID_V1.to_owned(),
        carried: CarriedState {
            source_snapshot: hash(snapshot),
            converted_state: [12; 32],
            published_source: [13; 32],
            monetary_rows: [14; 32],
            external_index: [8; 32],
            external_receipts: [9; 32],
            all_index: [10; 32],
            all_receipts: [11; 32],
            obligations: [15; 32],
        },
        runtime_certificate_sha256: [16; 32],
        release_sha256: [17; 32],
        dispositions_sha256: [18; 32],
        refused_triggers: SignedList::default(),
        stopped_sponsorships: SignedList::default(),
        lanes_sha256: hash(&lanes::encode(&lanes, height).unwrap()),
        lanes,
        reservations: ReservationTable {
            count: 87,
            sha256: [19; 32],
        },
        accepted_offline_remainders: accepted,
        transactions: [[22; 32], [23; 32]],
        evidence: [24; 32],
        replaces: [0; 32],
    };
    let message = choices.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &message));
    SignedChoices::assemble(choices, signatures).unwrap()
}
