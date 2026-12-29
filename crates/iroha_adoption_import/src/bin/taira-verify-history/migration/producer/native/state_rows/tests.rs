use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    events::data::sorafs::{SorafsReserveLedgerEvent, SorafsReserveLedgerEventKind},
    sns::ACCOUNT_ALIAS_SUFFIX_ID,
};
use norito::codec::Encode as _;

/// Signed originals. Their signatures cover the predecessor's encoding, so they
/// stay as they are. Their readers check the retained bytes, not a decoded ID.
const EVIDENCE: [&str; 2] = [
    "runtime/taira_time_ironwood/certificate",
    "sorafs/repair/certificate",
];

#[path = "tests/chosen.rs"]
mod choice;

/// The predecessor's nominal account frame around its embedded controller.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct Embedded(AccountController);
impl norito::SerializePayload for Embedded {
    fn serialize(&self, w: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, w)
    }
}

fn who(seed: u8) -> AccountController {
    AccountController::single(
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn table(accounts: &[&AccountController]) -> Addresses {
    accounts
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

fn old_pointer(old: &AccountController) -> Atom {
    let frame = norito::encode_canonical(&Embedded(old.clone())).unwrap();
    Atom::Pointer(encode_tlv(PointerType::AccountId, &frame).unwrap())
}

fn new_pointer(old: &AccountController) -> Atom {
    let frame = norito::encode_canonical(&old.account_id().unwrap()).unwrap();
    Atom::Pointer(encode_tlv(PointerType::AccountId, &frame).unwrap())
}

/// A balance in the data space `space`, or in the global scope for zero.
fn balance(space: u64) -> (AssetDefinitionId, AssetBalanceScope) {
    let definition = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let scope = match space {
        0 => AssetBalanceScope::Global,
        space => AssetBalanceScope::Dataspace(iroha_model_base::topology::DataSpaceId::new(space)),
    };
    (definition, scope)
}

fn old_balance(old: &AccountController, space: u64) -> Atom {
    let (definition, scope) = balance(space);
    let account = old.clone();
    let frame = norito::encode_canonical(&Balance {
        account,
        definition,
        scope,
    })
    .unwrap();
    Atom::Pointer(encode_tlv(PointerType::AssetId, &frame).unwrap())
}

fn new_balance(owner: &AccountId, space: u64) -> Atom {
    let (definition, scope) = balance(space);
    let id = AssetId::with_scope(definition, owner.clone(), scope);
    let frame = norito::encode_canonical(&id).unwrap();
    Atom::Pointer(encode_tlv(PointerType::AssetId, &frame).unwrap())
}

/// The old text address of an account.
fn text(old: &AccountController) -> String {
    retired_literal(&predecessor_id_bytes(old).unwrap(), TAIRA_DISCRIMINANT).unwrap()
}

fn blob(bytes: &[u8]) -> Atom {
    Atom::Pointer(encode_tlv(PointerType::Blob, bytes).unwrap())
}

fn record(atoms: Vec<Atom>) -> Vec<u8> {
    norito::encode_canonical(&ivm_abi::state_value::StateValueRecordV1 {
        schema_hash: [7; 32],
        atoms,
    })
    .unwrap()
}

fn path(text: &str) -> StatePath {
    text.parse().unwrap()
}

fn start(addresses: &Addresses) -> Rekey<'_> {
    Rekey::new(addresses, std::iter::empty()).unwrap()
}

/// The last look at finished rows, as `asset_state` takes it, and the summary. Here it also
/// searches the digests of the accounts in every row.
fn finish<'r>(
    rekey: Rekey<'_>,
    mut rows: impl Iterator<Item = (&'r StatePath, Option<&'r [u8]>)>,
) -> Checked<Summary> {
    let traces = rekey.traces()?;
    if rows.any(|(path, value)| traces.holds(path, value) || traces.mentions(path, value)) {
        return Err(1612);
    }
    Ok(rekey.summary())
}

#[test]
fn contract_rows_move_only_their_account_pointers() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, b) = (who(1), who(2));
    let addresses = table(&[&a]);
    let mut rekey = start(&addresses);
    let nested = |x: Atom, y: Atom| {
        record(vec![
            Atom::Tag(true),
            blob(b"note"),
            Atom::List(vec![vec![x, Atom::Bool(false)], vec![y, Atom::EnumCode(3)]]),
            Atom::Unit,
        ])
    };
    let key = |atom| hex::encode(record(vec![atom]));
    let (moved, value) = rekey
        .row(
            path(&format!("sc/aa/Wallet/{}", key(old_pointer(&a)))),
            nested(old_pointer(&b), old_pointer(&a)),
        )
        .unwrap();
    assert_eq!(
        moved,
        path(&format!("sc/aa/Wallet/{}", key(new_pointer(&a))))
    );
    assert_eq!(value, nested(new_pointer(&b), new_pointer(&a)));
    // A row without an account keeps every byte.
    let plain = (path("sc/aa/Total"), record(vec![blob(b"9")]));
    assert_eq!(rekey.row(plain.0.clone(), plain.1.clone()).unwrap(), plain);
    let rows = [(moved, value), plain];
    let summary = finish(
        rekey,
        rows.iter().map(|(path, value)| (path, Some(&value[..]))),
    )
    .unwrap();
    assert_eq!(
        (
            summary.contract_rows,
            summary.contract_keys,
            summary.contract_values,
            summary.accounts,
            // `b` has no typed row. Its ID still follows from its own key.
            summary.unlisted
        ),
        (2, 1, 1, 2, 1)
    );
}

#[test]
fn a_contract_row_that_cannot_be_rekeyed_exactly_is_refused() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, b) = (who(1), who(2));
    let mut addresses = table(&[&a]);
    let try_value = |addresses: &Addresses, value: Vec<u8>| {
        start(addresses).row(path("sc/aa/Owner"), value).err()
    };
    let owner = record(vec![old_pointer(&a)]);
    assert_eq!(try_value(&addresses, owner.clone()), None);
    // Already native: this table is not the predecessor's.
    assert_eq!(
        try_value(&addresses, record(vec![new_pointer(&a)])),
        Some(1602)
    );
    let mut long = owner.clone();
    long.push(0);
    assert_eq!(try_value(&addresses, long), Some(1603));
    // A structured pointer can hide an ID. A balance name has one form only.
    for (kind, code) in [
        (PointerType::AssetId, 1618),
        (PointerType::NoritoBytes, 1605),
        (PointerType::ProofBlob, 1605),
    ] {
        let atom = Atom::Pointer(encode_tlv(kind, b"x").unwrap());
        assert_eq!(try_value(&addresses, record(vec![atom])), Some(code));
    }
    assert_eq!(
        try_value(
            &addresses,
            record(vec![new_balance(&a.account_id().unwrap(), 0)])
        ),
        Some(1618)
    );
    for bad in ["sc/aa", "sc/aa/Map/0G", "sc/aa/Map/AB", "sc/aa/Map/00/00"] {
        assert_eq!(
            start(&addresses).row(path(bad), owner.clone()).err(),
            Some(1607)
        );
    }
    // The address table can never choose another account.
    let literal = addresses.keys().next().unwrap().clone();
    addresses.insert(literal, b.account_id().unwrap().to_string());
    assert_eq!(try_value(&addresses, owner), Some(1601));
}

#[test]
fn a_balance_name_moves_with_its_owner_in_keys_and_values() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // The State does not name `b`.
    let (a, b) = (who(1), who(2));
    let [new_a, new_b] = [&a, &b].map(|old| old.account_id().unwrap());
    let addresses = table(&[&a]);
    let mut rekey = start(&addresses);
    let key = |atom| hex::encode(record(vec![atom]));
    let (moved, value) = rekey
        .row(
            path(&format!("sc/aa/Limits/{}", key(old_balance(&a, 3)))),
            record(vec![old_balance(&b, 0), old_pointer(&a), blob(b"note")]),
        )
        .unwrap();
    assert_eq!(
        moved,
        path(&format!("sc/aa/Limits/{}", key(new_balance(&new_a, 3))))
    );
    let expected = vec![new_balance(&new_b, 0), new_pointer(&a), blob(b"note")];
    assert_eq!(value, record(expected));
    let summary = finish(rekey, [(&moved, Some(&value[..]))].into_iter()).unwrap();
    assert_eq!((summary.accounts, summary.unlisted), (2, 1));
}

#[test]
fn a_protocol_account_in_a_contract_gets_the_id_of_its_kind() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // The old form of a custody account is a public key that nobody can use.
    let custody = who(7);
    let id = AccountId::protocol(
        iroha_data_model::account::protocol_domains::ESCROW_CUSTODY,
        &[&[7]],
    );
    let mut addresses = Addresses::new();
    addresses.insert(text(&custody), id.to_string());
    let mut rekey = start(&addresses);
    let frame = norito::encode_canonical(&id).unwrap();
    let pointer = Atom::Pointer(encode_tlv(PointerType::AccountId, &frame).unwrap());
    let (_, value) = rekey
        .row(
            path("sc/aa/Held"),
            record(vec![old_pointer(&custody), old_balance(&custody, 0)]),
        )
        .unwrap();
    assert_eq!(value, record(vec![pointer, new_balance(&id, 0)]));
    // An address table without a usable ID never falls back to the key.
    addresses.insert(text(&custody), "no address".to_owned());
    let mut rekey = start(&addresses);
    let row = record(vec![old_pointer(&custody)]);
    assert_eq!(rekey.row(path("sc/aa/Held"), row).err(), Some(1601));
}

#[test]
fn a_text_address_is_found_also_if_the_state_does_not_know_the_account() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let address = text(&who(2));
    let none = Addresses::new();
    let scan =
        |at: &str, value: &[u8]| finish(start(&none), [(&path(at), Some(value))].into_iter());
    for inside in [
        address.clone(),
        format!("\"{address}\""),
        format!("a test of testing: {address}#1"),
    ] {
        assert_eq!(scan("sc/aa/Note", inside.as_bytes()).err(), Some(1612));
        // A native row has its own typed rule and its own scan.
        assert!(scan("future/row", inside.as_bytes()).is_ok());
    }
    let new = who(2).account_id().unwrap().to_string();
    let cut: String = address.chars().take(20).collect();
    let long = "test".repeat(1 << 11);
    for other in ["test", "a test", &cut, &new, &long] {
        let found = scan("sc/aa/Note", other.as_bytes());
        assert!(found.is_ok(), "{} bytes", other.len());
    }
}

fn name(owner: &AccountController, controller: &AccountController) -> Name {
    let selector = NameSelectorV1::new(ACCOUNT_ALIAS_SUFFIX_ID, "merchant").unwrap();
    Name {
        name_hash: selector.name_hash(),
        selector,
        owner: owner.clone(),
        ownership_generation: 4,
        controllers: vec![Controller {
            controller_type: ControllerType::Account,
            account_address: Some(predecessor_id_bytes(controller).unwrap()),
            resolver_template_id: None,
            payload: Metadata::default(),
        }],
        status: NameStatus::Active,
        pricing_class: 1,
        registered_at_ms: 10,
        expires_at_ms: 20,
        grace_expires_at_ms: 30,
        redemption_expires_at_ms: 40,
        metadata: Metadata::default(),
        auction: None,
    }
}

#[test]
fn a_name_keeps_its_term_and_generation_under_the_new_owner_id() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (a, b) = (who(1), who(2));
    let addresses = table(&[&a, &b]);
    let old = name(&a, &b);
    let key = record_storage_key(&old.selector);
    let mut rekey = start(&addresses);
    let (at, raw) = rekey.row(key.clone(), old.encode()).unwrap();
    assert_eq!(at, key);
    let new: NameRecordV1 = exact(&raw, 0).unwrap();
    assert_eq!(new.owner, a.account_id().unwrap());
    assert_eq!(
        new.controllers[0].account_address,
        Some(AccountAddress::from_account_id(&b.account_id().unwrap()).unwrap())
    );
    assert_eq!(
        (
            new.ownership_generation,
            new.registered_at_ms,
            new.expires_at_ms
        ),
        (4, 10, 20)
    );
    assert_eq!(
        (new.grace_expires_at_ms, new.redemption_expires_at_ms),
        (30, 40)
    );
    // A record stored under another name, or with trailing bytes, is refused.
    let mut rekey = start(&addresses);
    assert_eq!(
        rekey.row(path("sns/records/1/00"), old.encode()).err(),
        Some(1608)
    );
    let mut long = old.encode();
    long.push(0);
    assert_eq!(rekey.row(key, long).err(), Some(1608));
}

#[test]
fn a_suffix_keeps_its_terms_under_the_new_ids_of_its_accounts() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (steward, brand, fees) = (who(1), who(2), who(3));
    let addresses = table(&[&steward, &brand, &fees]);
    let reserved = |assigned_to| Reserved {
        normalized_label: "bank".to_owned(),
        assigned_to,
        release_at_ms: Some(9),
        note: "for the brand".to_owned(),
    };
    let fee_split = SuffixFeeSplitV1 {
        treasury_bps: 7_000,
        steward_bps: 3_000,
        referral_max_bps: 0,
        escrow_bps: 0,
    };
    let old = Policy {
        suffix_id: 2,
        suffix: "sora".to_owned(),
        steward: steward.clone(),
        status: SuffixStatus::Active,
        min_term_years: 1,
        max_term_years: 5,
        grace_period_days: 30,
        redemption_period_days: 60,
        referral_cap_bps: 100,
        reserved_labels: vec![reserved(Some(brand.clone())), reserved(None)],
        payment_asset_id: "coin".to_owned(),
        pricing: Vec::new(),
        fee_split,
        fund_splitter_account: fees.clone(),
        policy_version: 4,
        metadata: Metadata::default(),
    };
    let key = path("sns/policies/2");
    let mut rekey = start(&addresses);
    let (at, raw) = rekey.row(key.clone(), old.encode()).unwrap();
    assert_eq!(at, key);
    let new: SuffixPolicyV1 = exact(&raw, 0).unwrap();
    assert_eq!(new.steward, steward.account_id().unwrap());
    assert_eq!(new.fund_splitter_account, fees.account_id().unwrap());
    let owners = new.reserved_labels.iter();
    let owners: Vec<_> = owners.map(|label| label.assigned_to.clone()).collect();
    assert_eq!(owners, [Some(brand.account_id().unwrap()), None]);
    assert_eq!(new.reserved_labels[0].note, "for the brand");
    assert_eq!(
        (new.max_term_years, new.policy_version, new.fee_split),
        (5, 4, fee_split)
    );
    // The row of another suffix, and a byte too much.
    let mut long = old.encode();
    long.push(0);
    for (at, raw) in [(path("sns/policies/3"), old.encode()), (key, long)] {
        assert_eq!(rekey.row(at, raw).err(), Some(1610));
    }
}

#[test]
fn a_consumed_claim_stays_consumed_for_the_same_authority() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let a = who(1);
    let addresses = table(&[&a]);
    let old = OldClaim {
        marker_version: 1,
        authority: a.clone(),
        semantic_hash: [9; 32],
        first_transaction_hash: HashOf::from_untyped_unchecked(Hash::new(b"tx")),
    };
    let key = path(&claim_path(&a.encode(), &[9; 32]));
    let (at, raw) = start(&addresses).row(key.clone(), old.encode()).unwrap();
    // Core derives the key from the authority's current encoding.
    let id = a.account_id().unwrap();
    assert_eq!(at, path(&claim_path(&id.encode(), &[9; 32])));
    assert_ne!(at, key);
    let new: NewClaim = exact(&raw, 0).unwrap();
    assert_eq!(new.authority, id);
    assert_eq!(new.first_transaction_hash, old.first_transaction_hash);
    let mut rekey = start(&addresses);
    assert_eq!(
        rekey.row(path(&format!("{CLAIM}/00")), old.encode()).err(),
        Some(1611)
    );
    // A key without its record cannot be derived again.
    assert_eq!(rekey.absent(&key), Ok(None));
}

#[test]
fn an_unknown_row_with_an_old_account_is_refused_in_every_form() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let a = who(1);
    let addresses = table(&[&a]);
    let scan = |at: &str, value: Vec<u8>| {
        finish(
            start(&addresses),
            [(&path(at), Some(&value[..]))].into_iter(),
        )
        .err()
    };
    let bytes = predecessor_id_bytes(&a).unwrap();
    let literal = retired_literal(&bytes, TAIRA_DISCRIMINANT).unwrap();
    let AccountController::Single(key) = &a else {
        panic!("single key")
    };
    let framed = norito::encode_canonical(&Embedded(a.clone())).unwrap();
    let plain = [
        a.encode(),
        bytes.clone(),
        literal.clone().into_bytes(),
        framed,
    ];
    let digests = plain.iter().flat_map(|form| {
        [
            Hash::new(form).as_ref().to_vec(),
            Sha256::digest(form).to_vec(),
            blake3_256(form).to_vec(),
        ]
    });
    for form in digests.chain(plain.iter().cloned()) {
        let inside = [&b"prefix"[..], &form, b"suffix"].concat();
        assert_eq!(scan("future/row", inside.clone()), Some(1612));
        assert_eq!(
            scan(&format!("future/{}", hex::encode(&form)), vec![1]),
            Some(1612)
        );
        // Signed originals and retained occurrences keep the old form.
        for kept in EVIDENCE.into_iter().chain(["multisig/proposal/a/b"]) {
            assert_eq!(scan(kept, inside.clone()), None);
        }
    }
    // A public key is not an account ID, and neither is the new ID.
    assert_eq!(scan("future/row", key.to_bytes().1.to_vec()), None);
    assert_eq!(scan("future/row", a.account_id().unwrap().encode()), None);
}

/// The predecessor's reserve event, with the embedded authority.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::sorafs_reserve::ReservePersistedEventV1")]
struct OldEvent {
    sequence: u64,
    target_block_height: u64,
    event_index: u32,
    event: OldLedgerEvent,
}
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::data::sorafs::model::SorafsReserveLedgerEvent")]
struct OldLedgerEvent {
    kind: SorafsReserveLedgerEventKind,
    provider_id: Option<iroha_data_model::sorafs::capacity::ProviderId>,
    operation_id: Option<[u8; 32]>,
    policy_digest: [u8; 32],
    provider_revision: u64,
    resulting_lifecycle_stage: Option<iroha_data_model::sorafs::reserve::ReserveLifecycleStage>,
    authority: AccountController,
    occurred_at_unix_ms: u64,
}

#[test]
fn a_reserve_event_follows_the_active_policy_and_keeps_an_earlier_one() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let a = who(1);
    let addresses = table(&[&a]);
    let old = |policy_digest| {
        norito::encode_canonical(&OldEvent {
            sequence: 3,
            target_block_height: 40,
            event_index: 1,
            event: OldLedgerEvent {
                kind: SorafsReserveLedgerEventKind::PolicyActivated,
                provider_id: None,
                operation_id: None,
                policy_digest,
                provider_revision: 0,
                resulting_lifecycle_stage: None,
                authority: a.clone(),
                occurred_at_unix_ms: 77,
            },
        })
        .unwrap()
    };
    #[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
    #[norito_schema(
        name = "iroha_core::smartcontracts::isi::sorafs_reserve::ReservePersistedEventV1"
    )]
    struct Current {
        sequence: u64,
        target_block_height: u64,
        event_index: u32,
        event: SorafsReserveLedgerEvent,
    }
    let mut rekey = start(&addresses);
    rekey.reserve_policies.insert([5; 32], [6; 32]);
    let key = path("sorafs_reserve_event_v1_0000000000000003");
    for (before, after) in [([5; 32], [6; 32]), ([4; 32], [4; 32])] {
        let (at, raw) = rekey.row(key.clone(), old(before)).unwrap();
        assert_eq!(at, key);
        let new: Current =
            norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))
                .unwrap();
        assert_eq!(*new.event.policy_digest(), after);
        assert_eq!(*new.event.authority(), a.account_id().unwrap());
        assert_eq!((new.sequence, *new.event.occurred_at_unix_ms()), (3, 77));
    }
    // Another sequence, and truncated rows.
    let next = path("sorafs_reserve_event_v1_0000000000000004");
    assert_eq!(rekey.row(next, old([5; 32])).err(), Some(1615));
    assert_eq!(rekey.row(key, vec![1, 2]).err(), Some(1614));
    let appeal = path("sorafs_reserve_appeal_v1_00");
    assert_eq!(rekey.row(appeal, vec![1]).err(), Some(1614));
}

/// A canonical row of type `T` from its encoded members, with original accounts in them.
/// Direct fixed byte-array fields are dense. Encoding an array as a standalone value
/// frames each element instead, which is only correct inside a generic container.
fn members<T: norito::NoritoSerialize>(fields: &[Vec<u8>]) -> Vec<u8> {
    frame_bare_with_header_flags::<T>(&sorafs::join(fields), COMPACT_LEN).unwrap()
}

fn none() -> Vec<u8> {
    vec![0]
}

fn some(value: Vec<u8>) -> Vec<u8> {
    [vec![1], sorafs::join(&[value])].concat()
}

#[test]
fn an_appeal_of_a_provider_moves_with_both_of_its_accounts() {
    use iroha_data_model::sorafs::{
        capacity::ProviderId,
        reserve::{ReserveAppealRecordV1, ReserveAppealStatusV1, ReserveLifecycleStage},
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (provider, judge) = (who(1), who(2));
    let addresses = table(&[&provider, &judge]);
    let row = |decided: Vec<u8>| {
        members::<ReserveAppealRecordV1>(&[
            [7_u8; 32].to_vec(),
            ProviderId::new([4; 32]).encode(),
            provider.encode(),
            ReserveLifecycleStage::Active.encode(),
            format!("paid late, see {}", text(&provider)).encode(),
            none(),
            3_u64.encode(),
            ReserveAppealStatusV1::Pending.encode(),
            10_u64.encode(),
            decided,
            none(),
            none(),
        ])
    };
    let key = path(&format!("sorafs_reserve_appeal_v1_{}", "07".repeat(32)));
    for (decided, expected) in [
        (none(), None),
        (some(judge.encode()), Some(judge.account_id().unwrap())),
    ] {
        let (at, raw) = start(&addresses)
            .row(key.clone(), row(decided.clone()))
            .unwrap();
        assert_eq!(at, key);
        let new: ReserveAppealRecordV1 = norito::decode_canonical(&raw).unwrap();
        assert_eq!(new.submitted_by, provider.account_id().unwrap());
        assert_eq!(new.decided_by, expected);
        assert_eq!(new.reason, format!("paid late, see {}", text(&provider)));
        assert_eq!(new.submitted_at_unix, 10);
        // The provider wrote these words. The same words in a row without a text are a mistake.
        let look =
            |at: &StatePath| finish(start(&addresses), [(at, Some(&raw[..]))].into_iter()).err();
        assert_eq!(look(&at), None);
        assert_eq!(look(&path("lc/words")), Some(1612));
        let other = path(&format!("sorafs_reserve_appeal_v1_{}", "08".repeat(32)));
        let refused = start(&addresses).row(other, row(decided)).err();
        assert_eq!(refused, Some(1615));
    }
}

/// The rules of the reserves, an account under them and one movement. The digest of the rules
/// covers four accounts, and the other two rows name it.
#[test]
fn the_reserves_of_a_provider_follow_the_new_digest_of_their_rules() {
    use iroha_crypto::numeric::XorQuantity;
    use iroha_data_model::sorafs::{
        capacity::ProviderId,
        pin_registry::StorageClass,
        reserve::{
            ReserveDuration, ReserveLifecycleStage, ReserveMovementKindV1, ReserveMovementRecordV1,
            ReserveMovementStatusV1, ReservePolicyV1, ReserveProviderAccountV1, ReserveTier,
            history::ReserveStateV1,
        },
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (custody, treasury, office) = (who(1), who(2), who(3));
    let addresses = table(&[&custody, &treasury, &office]);
    let xor = |micro| XorQuantity::try_from_micro(micro).unwrap().encode();
    let provider = ProviderId::new([4; 32]);
    let rules = sorafs::join(&[
        1_u8.encode(),
        1_u64.encode(),
        none(),
        ReservePolicyV1::default().encode(),
        balance(0).0.encode(),
        custody.encode(),
        treasury.encode(),
        office.encode(),
        office.encode(),
        7_u16.encode(),
        30_u16.encode(),
        xor(1_000_000),
        4_u32.encode(),
        2_u32.encode(),
    ]);
    // The original digest is a fact of the original network. The conversion cannot make it.
    let digest = [5_u8; 32];
    let state = members::<ReserveStateV1>(&[
        sorafs::join(&[rules, digest.to_vec(), office.encode(), 5_u64.encode()]),
        sorafs::join(&[3_u64.encode(), 5_u64.encode(), 0_u32.encode()]),
    ]);
    let account = |digest: [u8; 32]| {
        members::<ReserveProviderAccountV1>(&[
            sorafs::join(&[
                provider.encode(),
                custody.encode(),
                ReserveTier::TierA.encode(),
                StorageClass::Hot.encode(),
                ReserveDuration::Monthly.encode(),
                4_u64.encode(),
            ]),
            digest.to_vec(),
            1_u64.encode(),
            xor(0),
            xor(0),
            xor(0),
            xor(0),
            ReserveLifecycleStage::Active.encode(),
            0_u16.encode(),
            0_u32.encode(),
            0_u32.encode(),
            1_u64.encode(),
            1_u64.encode(),
            1_u64.encode(),
        ])
    };
    let movement = members::<ReserveMovementRecordV1>(&[
        [8_u8; 32].to_vec(),
        provider.encode(),
        ReserveMovementKindV1::TopUp.encode(),
        xor(3),
        custody.encode(),
        1_u64.encode(),
        digest.to_vec(),
        ReserveMovementStatusV1::Approved.encode(),
        1_u64.encode(),
        some(office.encode()),
        some(2_u64.encode()),
        none(),
    ]);
    let at = [
        "sorafs_reserve_state_v1".to_owned(),
        format!("sorafs_reserve_provider_v1_{}", "04".repeat(32)),
        format!("sorafs_reserve_movement_v1_{}", "08".repeat(32)),
    ];
    let [state_at, account_at, movement_at] = at.map(|at| path(&at));
    let mut rekey = Rekey::new(&addresses, [(&state_at, &state[..])].into_iter()).unwrap();

    let (_, raw) = rekey.row(state_at, state.clone()).unwrap();
    let new = ReserveStateV1::decode_frame(&raw).unwrap();
    let after = new.policy.policy_digest;
    assert_ne!(after, digest);
    assert_eq!(new.policy.policy.digest().unwrap(), after);
    let ids = [&custody, &treasury, &office].map(|old| old.account_id().unwrap());
    let [custody_id, treasury_id, office_id] = ids;
    assert_eq!(new.policy.policy.custody_account, custody_id);
    assert_eq!(new.policy.policy.treasury_account, treasury_id);
    assert_eq!(new.policy.policy.operations_authority, office_id);
    assert_eq!(new.policy.policy.decision_authority, office_id);
    assert_eq!(new.policy.activated_by, office_id);

    for (before, expected) in [(digest, after), ([6; 32], [6; 32])] {
        // An account under rules that are no longer in force keeps their digest.
        let (_, raw) = rekey.row(account_at.clone(), account(before)).unwrap();
        let new: ReserveProviderAccountV1 = norito::decode_canonical(&raw).unwrap();
        assert_eq!(new.policy_digest, expected);
        assert_eq!(new.terms.provider_id, provider);
        let mut fields =
            sorafs::split::<14>(sorafs::payload::<ReserveProviderAccountV1>(&raw).unwrap())
                .unwrap();
        let mut terms = sorafs::split::<6>(&fields[0]).unwrap();
        assert_eq!(terms[1], custody_id.encode());
        // Only these two fields changed.
        terms[1] = custody.encode();
        fields[0] = sorafs::join(&terms);
        fields[1] = before.to_vec();
        assert_eq!(
            members::<ReserveProviderAccountV1>(&fields),
            account(before)
        );
    }
    let (_, raw) = rekey.row(movement_at.clone(), movement.clone()).unwrap();
    let new: ReserveMovementRecordV1 = norito::decode_canonical(&raw).unwrap();
    assert_eq!(new.requested_by, custody_id);
    assert_eq!(new.decided_by, Some(office_id));
    assert_eq!((new.policy_digest, new.movement_id), (after, [8; 32]));
    // A row at the place of another one.
    assert_eq!(rekey.row(movement_at, account(digest)).err(), Some(1614));
    assert_eq!(rekey.row(account_at, movement).err(), Some(1614));
}

#[test]
fn an_admission_moves_its_signer_and_nothing_that_the_council_signed() {
    use iroha_data_model::sorafs::provider_admission::history::AdmissionHistoryRecordV1;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let owner = who(1);
    let addresses = table(&[&owner]);
    let row = |before: Vec<u8>, owner: Vec<u8>| {
        members::<AdmissionHistoryRecordV1>(&[
            [2_u8; 32].to_vec(),
            none(),
            1_u64.encode(),
            before,
            5_u64.encode(),
            6_u64.encode(),
            owner,
            false.encode(),
            vec![1_u8, 2].encode(),
        ])
    };
    let place = |end: &str| {
        let provider = "04".repeat(32);
        path(&format!("sorafs/provider_admission/{provider}/{end}"))
    };
    let mut rekey = start(&addresses);
    for end in ["head", "history/1"] {
        let (at, raw) = rekey
            .row(place(end), row(none(), some(owner.encode())))
            .unwrap();
        assert_eq!(at, place(end));
        let new = AdmissionHistoryRecordV1::decode_frame(&raw).unwrap();
        assert_eq!(new.owner, Some(owner.account_id().unwrap()));
        assert_eq!((new.revision, new.height, new.material), (1, 5, vec![1, 2]));
        // Without an owner there is nothing to move.
        let plain = row(none(), none());
        assert_eq!(
            rekey.row(place(end), plain.clone()),
            Ok((place(end), plain))
        );
        // A second revision names the bytes of the first one, and needs a rule of its own.
        let second = row(some([3_u8; 32].encode()), some(owner.encode()));
        assert_eq!(rekey.row(place(end), second).err(), Some(1616));
    }
    let signed = (place("history_bytes"), vec![9, 9]);
    assert_eq!(rekey.row(signed.0.clone(), signed.1.clone()), Ok(signed));
}

/// The digest that ends the path of a counter: BLAKE3 over the framed ID of the account.
fn counter(frame: &[u8]) -> String {
    hex::encode(blake3_256(frame))
}

#[test]
fn a_counter_gets_the_key_of_the_new_account_and_keeps_its_numbers() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // `gone` is in no table of accounts. Only a pin names it.
    let (known, gone, stranger) = (who(1), who(2), who(3));
    let addresses = table(&[&known]);
    let others = BTreeSet::from([text(&gone)]);
    let old = |old: &AccountController| {
        counter(&norito::encode_canonical(&Embedded(old.clone())).unwrap())
    };
    let new = |old: &AccountController| {
        counter(&norito::encode_canonical(&old.account_id().unwrap()).unwrap())
    };
    let numbers = vec![1, 0, 0, 0, 0, 0, 0, 0, 64, 1];
    for kind in [
        "sorafs_pin_accounting_v1/authority",
        "da_ingest_quota_v1/authority",
    ] {
        for account in [&known, &gone] {
            assert_ne!(old(account), new(account));
            let from = path(&format!("{kind}/{}", old(account)));
            let to = path(&format!("{kind}/{}", new(account)));
            let mut rekey = start(&addresses).with(&others);
            assert_eq!(rekey.stays(&from, &numbers), Ok(None));
            assert_eq!(
                rekey.row(from.clone(), numbers.clone()),
                Ok((to.clone(), numbers.clone()))
            );
            // An undo row that only says that the row was absent gets the same key.
            assert_eq!(rekey.absent(&from), Ok(Some(to)));
        }
        let from = path(&format!("{kind}/{}", old(&stranger)));
        let mut rekey = start(&addresses).with(&others);
        assert_eq!(rekey.row(from.clone(), numbers.clone()), Err(1621));
        assert_eq!(rekey.absent(&from), Ok(None));
        // Nobody can unpin, so an unknown pin account is an error. A counter of uploads can
        // belong to an account that is gone.
        let left = rekey.stays(&from, &numbers).unwrap();
        assert_eq!(left.is_some(), kind.starts_with(UPLOADS), "{kind}");
        assert!(left.is_none_or(|left| left.owner.is_empty() && !left.signed));
        // Without the names from the pins, the account that is gone has no key.
        let from = path(&format!("{kind}/{}", old(&gone)));
        assert_eq!(start(&addresses).row(from, vec![1]), Err(1621));
    }
}

#[test]
fn the_order_to_renew_a_name_stays_with_its_owner() {
    use iroha_data_model::alias_setup::ResolvedDataSpaceV1;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let owner = who(1);
    let addresses = table(&[&owner]);
    let space = |name: &str| {
        AliasTargetV1::Dataspace(ResolvedDataSpaceV1::new(
            name.parse().unwrap(),
            iroha_model_base::topology::DataSpaceId::new(7),
        ))
    };
    let row = |version| Renewal {
        version,
        target: space("bank"),
        owner: owner.clone(),
        revision: 5,
        config: Some(AliasAutoRenewConfigV1 {
            term_years: 1,
            policy_version: 2,
            payment_asset: balance(0).0,
            max_amount: iroha_primitives::numeric::Quantity::from(9_u32),
            renew_before_expiry_ms: 11,
            retry_backoff_ms: 12,
            max_failures: 3,
        }),
        failure_count: 2,
        next_retry_at_ms: Some(77),
        suspended_reason: None,
    };
    let key = alias_auto_renew_storage_key(&space("bank")).unwrap();
    assert!(key.as_ref().starts_with("sns/auto_renew/"));
    let mut rekey = start(&addresses);
    let (at, raw) = rekey.row(key.clone(), row(1).encode()).unwrap();
    assert_eq!(at, key);
    let new: AliasAutoRenewStateV1 = exact(&raw, 0).unwrap();
    let old = row(1);
    assert_eq!(new.owner, owner.account_id().unwrap());
    assert_eq!((new.target, new.config), (old.target, old.config));
    assert_eq!(
        (new.revision, new.failure_count, new.next_retry_at_ms),
        (5, 2, Some(77))
    );
    // Another version, another name, and a byte too much.
    let mut long = row(1).encode();
    long.push(0);
    for (at, raw) in [
        (key.clone(), row(2).encode()),
        (
            alias_auto_renew_storage_key(&space("shop")).unwrap(),
            row(1).encode(),
        ),
        (key, long),
    ] {
        assert_eq!(rekey.row(at, raw).err(), Some(1622));
    }
}

#[test]
fn a_retail_limit_moves_with_the_digest_that_joins_its_two_rows() {
    use iroha_data_model::asset::retail_daily_limit::{
        RetailDailyActivationV1, RetailDailyLimitPolicyV1, RetailInstitutionalExceptionV1,
        retail_activation_state_path_v1, retail_policy_state_path_v1,
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (issuer, bank, reserve) = (who(1), who(2), who(3));
    let addresses = table(&[&issuer, &bank, &reserve]);
    let (coin, _) = balance(0);
    let space = iroha_model_base::topology::DataSpaceId::new(7);
    let key = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
    let policy = |revision: u64| {
        members::<RetailDailyLimitPolicyV1>(&[
            coin.encode(),
            space.encode(),
            revision.encode(),
            iroha_primitives::numeric::Quantity::from(100_u32).encode(),
            issuer.encode(),
            key.public_key().encode(),
            bank.encode(),
            reserve.encode(),
            BTreeSet::<RetailInstitutionalExceptionV1>::new().encode(),
        ])
    };
    let activation = |policy: &[u8]| {
        norito::encode_canonical(&RetailDailyActivationV1 {
            asset_definition_id: coin.clone(),
            physical_dataspace: space,
            policy_digest: Hash::new(policy).into(),
            activated_at_ms: 5,
            enforce_from_day_start_ms: 86_400_000,
        })
        .unwrap()
    };
    let old = policy(1);
    let rows = [
        (retail_activation_state_path_v1(&coin), activation(&old)),
        (retail_policy_state_path_v1(&coin, space), old),
    ];
    let mut rekey =
        Rekey::new(&addresses, rows.iter().map(|(path, raw)| (path, &raw[..]))).unwrap();
    let [marker, limit] = rows.clone().map(|(path, raw)| {
        let (at, raw) = rekey.row(path.clone(), raw).unwrap();
        assert_eq!(at, path);
        raw
    });
    let new: RetailDailyLimitPolicyV1 = norito::decode_canonical(&limit).unwrap();
    assert_eq!(new.identity_issuer, issuer.account_id().unwrap());
    assert_eq!(new.monetary_issuer_account, bank.account_id().unwrap());
    assert_eq!(new.reserve_account, reserve.account_id().unwrap());
    assert_eq!(new.identity_issuer_public_key, *key.public_key());
    // The opening of the State makes this digest again and compares.
    assert_eq!(marker, activation(&limit));
    // A marker of a policy that no row holds.
    let (at, _) = &rows[0];
    let refused = rekey.row(at.clone(), activation(&policy(2)));
    assert_eq!(refused.err(), Some(1626));
    // A policy at another place, and a broken one. The conversion starts and names the row.
    let other = retail_policy_state_path_v1(&coin, iroha_model_base::topology::DataSpaceId::new(8));
    for (at, raw) in [(other, policy(1)), (rows[1].0.clone(), vec![1])] {
        let mut rekey = Rekey::new(&addresses, [(&at, &raw[..])].into_iter()).unwrap();
        assert_eq!(rekey.row(at.clone(), raw.clone()).err(), Some(1626));
    }
}

#[test]
fn a_retail_movement_stays_in_the_archive_if_it_names_an_account() {
    use iroha_data_model::{
        asset::RetailMonetaryPurposeV1 as Purpose,
        isi::retail_daily_limit::RetailMonetaryMovementV1,
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let customer = who(1);
    let addresses = table(&[&customer]);
    let row = |purpose: Purpose, account| {
        members::<RetailMonetaryMovementV1>(&[
            balance(0).0.encode(),
            purpose.encode(),
            account,
            iroha_primitives::numeric::Quantity::from(100_u32).encode(),
            [6_u8; 32].encode(),
        ])
    };
    let at = path("retail_day_monetary_operation_v1/aa/06");
    let mut rekey = start(&addresses);
    let mint = row(Purpose::MintToReserve, none());
    assert_eq!(rekey.stays(&at, &mint), Ok(None));
    assert_eq!(rekey.row(at.clone(), mint.clone()), Ok((at.clone(), mint)));
    let credit = row(Purpose::CreditRetail, some(customer.encode()));
    let left = rekey.stays(&at, &credit).unwrap().unwrap();
    assert_eq!((left.owner, left.signed), (text(&customer), false));
    // It must never go on by itself, and neither must a row that nobody can read.
    for raw in [credit, vec![1]] {
        assert_eq!(rekey.row(at.clone(), raw).err(), Some(1626));
    }
}

/// The predecessor's row for a sealed transaction.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::tx::PendingSealedTransactionCommitment")]
struct OldPending {
    payload: OldSealed,
    commit_height: u64,
    commit_index: u64,
}
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::transaction::signed::model::SealedTransactionCommitmentPayload"
)]
struct OldSealed {
    network_id: iroha_data_model::NetworkId,
    authority: AccountController,
    commitment: Hash,
    reveal_after_height: u64,
    reveal_deadline_height: u64,
    nonce: Option<std::num::NonZeroU64>,
}

/// A sealed transaction of an account, that ends with the block `deadline`.
fn sealed(authority: &AccountController, deadline: u64) -> Vec<u8> {
    norito::to_bytes(&OldPending {
        payload: OldSealed {
            network_id: iroha_data_model::NetworkId::from(HashOf::<
                iroha_data_model::block::BlockHeader,
            >::from_untyped_unchecked(
                Hash::new(b"genesis")
            )),
            authority: authority.clone(),
            commitment: Hash::new(b"hidden"),
            reveal_after_height: 5,
            reveal_deadline_height: deadline,
            nonce: None,
        },
        commit_height: 4,
        commit_index: 0,
    })
    .unwrap()
}

#[test]
fn a_kind_of_the_archive_names_its_owner_and_never_goes_on() {
    use iroha_data_model::asset::retail_daily_limit::{
        RetailIdentityAttestationV1, RetailIdentityCommitmentV1,
    };
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let owner = who(1);
    let none_known = Addresses::new();
    let mut rekey = start(&none_known);
    let name = text(&owner);
    let lease = iroha_primitives::json::Json::from_raw_json(format!(
        r#"{{"expires_at_height":30,"program_id":{{"name":"shop","sponsor":"{name}"}}}}"#
    ))
    .unwrap();
    let identity = members::<RetailIdentityAttestationV1>(&[
        sorafs::join(&[
            "domain".to_owned().encode(),
            balance(0).0.encode(),
            iroha_model_base::topology::DataSpaceId::new(7).encode(),
            1_u64.encode(),
            owner.encode(),
            RetailIdentityCommitmentV1 { digest: [1; 32] }.encode(),
            [2_u8; 32].encode(),
        ]),
        // The list never opens the signature.
        vec![0; 8],
    ]);
    for (at, raw, owner, signed, detail) in [
        (
            "sealed_tx_commitment_aa",
            sealed(&owner, 90),
            &name,
            true,
            "reveal_deadline_height=90",
        ),
        (
            "pkdeploy_verified_fee_sponsor_vault_allocation_aa",
            norito::to_bytes(&lease).unwrap(),
            &name,
            true,
            "expires_at_height=30",
        ),
        ("retail_day_identity_v1/aa/7/bb", identity, &name, false, ""),
        // These name nobody, or nobody can read them.
        (
            "pkdeploy_fee_sponsor_vault_allocation_usage_aa",
            vec![1],
            &String::new(),
            false,
            "",
        ),
        (
            "sorafs_repair_task_v1_aa",
            vec![1],
            &String::new(),
            false,
            "",
        ),
        (
            "sealed_tx_commitment_aa",
            vec![1],
            &String::new(),
            false,
            "",
        ),
        (
            "pkdeploy_verified_fee_sponsor_vault_allocation_aa",
            vec![1],
            &String::new(),
            false,
            "",
        ),
        (
            "retail_day_identity_v1/aa/7/bb",
            vec![1],
            &String::new(),
            false,
            "",
        ),
    ] {
        let at = path(at);
        let left = rekey.stays(&at, &raw).unwrap().unwrap();
        assert_eq!(
            (&left.owner, left.signed, left.detail.as_str()),
            (owner, signed, detail),
            "{at}"
        );
        assert_ne!(left.why, "a row that the conversion does not carry", "{at}");
        assert_eq!(rekey.row(at.clone(), raw).err(), Some(1620), "{at}");
        assert_eq!(rekey.absent(&at), Ok(None), "{at}");
    }
}

#[test]
fn a_kind_without_a_decision_or_without_a_rule_refuses_the_state() {
    let none = Addresses::new();
    let mut rekey = start(&none);
    for (at, code) in [
        ("future/row", 1619),
        ("sc/native/other_v1/aa", 1619),
        ("sorafs_orderbook_policy_v1", 1620),
        ("sc/aa/ValidationFeeRewards/bb", 1620),
    ] {
        let at = path(at);
        assert_eq!(rekey.row(at.clone(), vec![1]), Err(code), "{at}");
        assert_eq!(rekey.absent(&at), Err(code), "{at}");
        assert_eq!(rekey.stays(&at, &[1]), Ok(None), "{at}");
        assert_eq!(contract(&at), None, "{at}");
    }
    // A kind without an account goes on as it is.
    let plain = (path("lc/aa"), vec![1]);
    assert_eq!(rekey.row(plain.0.clone(), plain.1.clone()), Ok(plain));
}
