//! `R`, `D` and the keyed-table mapping against the re-keying vectors
//! (`fixtures/account/rekey_vectors.json`, section 10).

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::account::{MultisigMember, MultisigPolicy};
use norito::json::Value;

use super::*;

/// Minamoto's chain discriminant (`sora`).
pub(super) const SORA: u16 = 0x02F1;

pub(super) fn vectors() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/account/rekey_vectors.json"
    );
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    norito::json::from_str(&text).expect("the re-keying vectors parse")
}

pub(super) fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("`{key}` is a list"))
}

pub(super) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("`{key}` is a string"))
}

pub(super) fn nested<'a>(value: &'a Value, key: &str, inner: &str) -> &'a str {
    text(value.get(key).unwrap_or_else(|| panic!("`{key}`")), inner)
}

pub(super) fn bytes(value: &Value, key: &str) -> Vec<u8> {
    hex::decode(text(value, key)).unwrap_or_else(|error| panic!("`{key}` is hex: {error}"))
}

pub(super) fn domain_of(entry: &Value) -> ProtocolDomain {
    *protocol_domains::ALL
        .iter()
        .find(|domain| domain.as_bytes() == text(entry, "domain_ascii").as_bytes())
        .expect("a registered domain")
}

pub(super) fn fields_of(entry: &Value) -> Vec<Vec<u8>> {
    list(entry, "fields_hex")
        .iter()
        .map(|field| hex::decode(field.as_str().expect("hex field")).expect("hex field"))
        .collect()
}

/// `D` loaded with every derived vector, as the import loads it from State.
pub(super) fn rekey_with_derived(root: &Value) -> AdoptionRekey {
    let mut rekey = AdoptionRekey::new();
    for entry in list(root, "derived") {
        let fields = fields_of(entry);
        let retired = rekey
            .insert_derived(DerivedRow {
                domain: domain_of(entry),
                predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
                fields,
                stored: Some(bytes(entry, "retired_id_hex")),
            })
            .expect("a derived vector enters D");
        assert_eq!(retired, bytes(entry, "retired_id_hex"));
    }
    rekey
}

fn new_id(entry: &Value) -> AccountIdBytes {
    AccountIdBytes::parse(&bytes(entry, "new_id_hex")).expect("a new ID parses")
}

#[test]
fn r_maps_every_positive_vector() {
    let root = vectors();
    let positives = list(&root, "positive");
    assert_eq!(positives.len(), 30);
    for entry in positives {
        let case = text(entry, "case_id");
        let retired = bytes(entry, "retired_id_hex");
        let rekeyed =
            rekey_controller_id(&retired).unwrap_or_else(|error| panic!("{case}: {error}"));
        assert_eq!(rekeyed, new_id(entry), "{case}");
        assert_eq!(
            rekeyed.to_i105(SORA),
            nested(entry, "new_i105", "sora"),
            "{case}"
        );
        assert_eq!(
            AdoptionRekey::new().rekey(&retired).expect(case),
            rekeyed,
            "{case}"
        );

        let literal = nested(entry, "retired_i105", "sora");
        assert_eq!(
            decode_retired_literal(literal, SORA).expect(case),
            retired,
            "{case}"
        );
        assert_eq!(
            retired_literal(&retired, SORA).expect(case),
            literal,
            "{case}"
        );

        // The retired payload is the section 3.2 preimage: the controller it
        // carries commits to the same ID.
        let controller = retired_controller(&retired).expect(case);
        assert_eq!(commitment_of_controller(&controller), Ok(rekeyed), "{case}");
        let class = match text(entry, "class") {
            "single" => AccountClass::SingleKey,
            "multisig" => AccountClass::Multisig,
            other => panic!("{case}: class {other}"),
        };
        assert_eq!(rekeyed.class(), class, "{case}");
    }
}

#[test]
fn r_refuses_every_negative_vector_with_its_code_and_category() {
    let root = vectors();
    let negatives = list(&root, "negative");
    assert_eq!(negatives.len(), 23);
    let named: BTreeSet<&str> = root
        .get("refusals")
        .and_then(Value::as_object)
        .expect("refusal names")
        .keys()
        .map(String::as_str)
        .collect();
    for entry in negatives {
        let case = text(entry, "case_id");
        let code = text(entry, "retired_decoder_error");
        let category = text(entry, "refusal");
        assert!(named.contains(category), "{case}");
        if entry.get("input_hex").is_some() {
            let refused = rekey_controller_id(&bytes(entry, "input_hex")).expect_err(case);
            assert_eq!(refused.code_str(), code, "{case}: {refused}");
            assert_eq!(
                RetiredRefusalCategory::of(&refused).as_str(),
                category,
                "{case}"
            );
        }
        let refused = decode_retired_literal(text(entry, "i105"), SORA).expect_err(case);
        assert_eq!(refused.code_str(), code, "{case}: {refused}");
        assert_eq!(
            RetiredRefusalCategory::of(&refused).as_str(),
            category,
            "{case}"
        );
    }
}

#[test]
fn a_decodable_non_canonical_spelling_is_refused() {
    let root = vectors();
    let entry = &list(&root, "positive")[0];
    let literal = nested(entry, "retired_i105", "sora");
    // The same ID under the `test` sentinel is a wrong-network literal.
    let retired = bytes(entry, "retired_id_hex");
    let other_chain = retired_literal(&retired, 0x0171).expect("encodes");
    assert_eq!(
        RetiredRefusalCategory::of(&decode_retired_literal(&other_chain, SORA).unwrap_err()),
        RetiredRefusalCategory::WrongNetwork
    );
    assert_ne!(other_chain, literal);
    // Bytes with an appended byte never reach the formula.
    let mut trailing = retired;
    trailing.push(0);
    assert_eq!(
        rekey_controller_id(&trailing).unwrap_err().code_str(),
        "ERR_UNEXPECTED_TRAILING_BYTES"
    );
}

#[test]
fn derived_accounts_enter_d_first() {
    let root = vectors();
    let derived = list(&root, "derived");
    assert_eq!(derived.len(), 4);
    let rekey = rekey_with_derived(&root);
    for entry in derived {
        let case = text(entry, "case_id");
        let domain = domain_of(entry);
        let fields = fields_of(entry);
        let retired = bytes(entry, "retired_id_hex");
        assert_eq!(domain.owner(), text(entry, "owner"), "{case}");

        // The predecessor's derivation, which the fixture's derived key pins.
        let slices: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();
        assert_eq!(
            hex::encode(predecessor_non_signing_key(domain.as_bytes(), &slices)),
            text(entry, "derived_ed25519_key_hex"),
            "{case}"
        );
        assert_eq!(
            PredecessorDerivation::NonSigningKey(fields.clone()).retired_id(domain),
            retired,
            "{case}"
        );
        let key: [u8; 32] = bytes(entry, "derived_ed25519_key_hex")
            .try_into()
            .expect("32 bytes");
        assert_eq!(retired_ed25519_id(&key), retired, "{case}");

        let entry_d = rekey.derived_entry(&retired).expect(case);
        assert_eq!(entry_d.new_id, new_id(entry), "{case}");
        assert_eq!(rekey.rekey(&retired).expect(case), new_id(entry), "{case}");
        assert_eq!(new_id(entry).class(), AccountClass::Protocol, "{case}");
        // Without D the single-key step gives another ID.
        assert_eq!(
            hex::encode(rekey_controller_id(&retired).expect(case).as_bytes()),
            text(entry, "single_key_branch_id_hex"),
            "{case}"
        );
    }
}

#[test]
fn d_refuses_mismatches_conflicts_and_foreign_domains() {
    let root = vectors();
    let entry = &list(&root, "derived")[0];
    let domain = domain_of(entry);
    let fields = fields_of(entry);
    let row = DerivedRow {
        domain,
        predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
        fields: fields.clone(),
        stored: Some(bytes(entry, "retired_id_hex")),
    };
    let mut rekey = AdoptionRekey::new();
    rekey.insert_derived(row.clone()).expect("enters");
    // The same row again is the same entry.
    rekey.insert_derived(row.clone()).expect("idempotent");

    // The same old ID with other adoption fields.
    let mut conflicting = row.clone();
    conflicting.fields.push(b"extra".to_vec());
    assert!(matches!(
        rekey.insert_derived(conflicting),
        Err(RekeyRefusal::DerivedConflict { retired }) if retired == bytes(entry, "retired_id_hex")
    ));

    // A stored custody account other than the one the fields derive.
    let mut mismatched = row.clone();
    mismatched.stored = Some(bytes(&list(&root, "derived")[1], "retired_id_hex"));
    assert!(matches!(
        AdoptionRekey::new().insert_derived(mismatched),
        Err(RekeyRefusal::StoredAccountMismatch { .. })
    ));

    // Test-only domains have no D entry.
    let mut foreign = row.clone();
    foreign.domain = protocol_domains::test_only::PROTOCOL_ACCOUNT;
    assert!(matches!(
        AdoptionRekey::new().insert_derived(foreign),
        Err(RekeyRefusal::UnregisteredDomain { .. })
    ));

    // The contract-subject domain takes only the contract-subject derivation.
    let mut subject_domain = row;
    subject_domain.domain = protocol_domains::CONTRACT_SUBJECT;
    assert!(matches!(
        AdoptionRekey::new().insert_derived(subject_domain),
        Err(RekeyRefusal::DerivationDomainMismatch { .. })
    ));
}

/// A contract address and the Ed25519 key of its subject account before the
/// cutover. The address is the one the data model derived before the cutover
/// from the network of genesis hash `Hash::new(b"adoption re-keying contract
/// subject")`, the Ed25519 deployer of seed `[7; 32]`, nonce 0 and the universal
/// data space; the key is what `ContractAddress::subject_id` embedded for it
/// (both cross-checked against the data model before the flip).
const SUBJECT_ADDRESS: &str = "irohac1qyqqqqqqqqqqqqzdxunrxtm4v9a3nf9lfu7vy4w4y4rwlhcqard2w";
const SUBJECT_KEY_HEX: &str = "aa04941eb843b682c7a85d20989703ab256f2d6612205f7cd9fd41dc472695c5";

#[test]
fn contract_subjects_derive_from_the_hash_to_point_key() {
    use std::str::FromStr as _;

    let address = ContractAddress::from_str(SUBJECT_ADDRESS).expect("a contract address");
    assert_eq!(
        hex::encode(predecessor_contract_subject_key(&address)),
        SUBJECT_KEY_HEX
    );
    let predecessor = PredecessorDerivation::ContractSubject(address.clone());
    let retired = predecessor.retired_id(protocol_domains::CONTRACT_SUBJECT);
    assert_eq!(
        retired,
        retired_ed25519_id(
            &hex::decode(SUBJECT_KEY_HEX)
                .expect("hex")
                .try_into()
                .expect("32 bytes")
        )
    );

    let fields = vec![address.as_str().as_bytes().to_vec()];
    let mut rekey = AdoptionRekey::new();
    rekey
        .insert_derived(DerivedRow {
            domain: protocol_domains::CONTRACT_SUBJECT,
            predecessor: predecessor.clone(),
            fields: fields.clone(),
            stored: Some(retired.clone()),
        })
        .expect("enters");
    assert_eq!(
        rekey.rekey(&retired).expect("maps"),
        AccountIdBytes::protocol(protocol_domains::CONTRACT_SUBJECT, &[&fields[0]])
    );
    assert!(matches!(
        AdoptionRekey::new().insert_derived(DerivedRow {
            domain: protocol_domains::ESCROW_CUSTODY,
            predecessor,
            fields,
            stored: None,
        }),
        Err(RekeyRefusal::DerivationDomainMismatch { .. })
    ));
}

#[test]
fn candidates_enter_d_only_when_their_old_id_is_in_state() {
    let root = vectors();
    let entry = list(&root, "derived")
        .iter()
        .find(|entry| text(entry, "domain_ascii") == "iroha:sccp:v1:route-escrow")
        .expect("the SCCP route escrow vector");
    let fields = fields_of(entry);
    let row = DerivedRow {
        domain: domain_of(entry),
        predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
        fields,
        stored: None,
    };
    let retired = bytes(entry, "retired_id_hex");

    let mut absent = AdoptionRekey::new();
    assert!(
        !absent
            .insert_candidate(row.clone(), &BTreeSet::new())
            .expect("no refusal")
    );
    assert!(absent.derived_entry(&retired).is_none());
    // Without its D entry the candidate's old ID would take the single-key
    // step.
    assert_ne!(absent.rekey(&retired).expect("maps"), new_id(entry));

    let mut present = AdoptionRekey::new();
    let in_state = BTreeSet::from([retired.clone()]);
    assert!(present.insert_candidate(row, &in_state).expect("enters"));
    assert_eq!(present.rekey(&retired).expect("maps"), new_id(entry));
}

#[test]
fn keyed_tables_are_rebuilt_in_new_id_order() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let mut rows: Vec<(Vec<u8>, String)> = Vec::new();
    for entry in list(&root, "positive").iter().chain(list(&root, "derived")) {
        rows.push((
            bytes(entry, "retired_id_hex"),
            text(entry, "case_id").to_owned(),
        ));
    }
    let old_order: Vec<String> = {
        let mut sorted = rows.clone();
        sorted.sort();
        sorted.into_iter().map(|(_, case)| case).collect()
    };
    let table = rekey
        .account_table(rows.iter().map(|(retired, _)| retired.clone()), SORA)
        .expect("a table");
    let rebuilt = table.rekey_account_keyed(rows.clone(), Ok).expect("maps");
    assert_eq!(rebuilt.len(), rows.len());
    let new_order: Vec<String> = rebuilt.values().cloned().collect();
    assert_ne!(new_order, old_order, "the key order changes");
    let keys: Vec<AccountIdBytes> = rebuilt.keys().copied().collect();
    let mut sorted = keys.clone();
    sorted.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert_eq!(keys, sorted, "rows follow the new byte order");
    // Single-key IDs first, then multisig, then protocol (section 2.3).
    let classes: Vec<AccountClass> = keys.iter().map(AccountIdBytes::class).collect();
    let mut class_sorted = classes.clone();
    class_sorted.sort();
    assert_eq!(classes, class_sorted);
    assert_eq!(classes.last(), Some(&AccountClass::Protocol));
    for (retired, case) in rows {
        assert_eq!(rebuilt[&rekey.rekey(&retired).expect("maps")], case);
    }
}

#[test]
fn keyed_tables_list_every_refusal() {
    let root = vectors();
    let positive = &list(&root, "positive")[0];
    let invalid = list(&root, "negative")
        .iter()
        .find(|entry| text(entry, "refusal") == "invalid_key")
        .expect("an invalid-key vector");

    // Two derived rows with different predecessor fields and the same
    // adoption fields: two old IDs, one new ID.
    let entry = &list(&root, "derived")[0];
    let domain = domain_of(entry);
    let fields = fields_of(entry);
    let mut other_fields = fields.clone();
    other_fields[0][0] ^= 1;
    let mut rekey = AdoptionRekey::new();
    let first = rekey
        .insert_derived(DerivedRow {
            domain,
            predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
            fields: fields.clone(),
            stored: None,
        })
        .expect("enters");
    let second = rekey
        .insert_derived(DerivedRow {
            domain,
            predecessor: PredecessorDerivation::NonSigningKey(other_fields),
            fields,
            stored: None,
        })
        .expect("enters");
    assert_ne!(first, second);

    // The account table refuses the invalid key and the collision, by old ID.
    let ids = [
        bytes(positive, "retired_id_hex"),
        bytes(invalid, "input_hex"),
        first.clone(),
        second.clone(),
    ];
    let refusals = rekey.account_table(ids.clone(), SORA).expect_err("refused");
    assert_eq!(refusals.len(), 2, "{refusals:?}");
    let (low, high) = if first < second {
        (first.clone(), second.clone())
    } else {
        (second.clone(), first.clone())
    };
    let collision = refusals
        .iter()
        .position(|refusal| {
            matches!(
                refusal,
                RekeyRefusal::Collision { first: a, second: b, .. } if *a == low && *b == high
            )
        })
        .expect("the collision is listed");
    let invalid_key = refusals
        .iter()
        .position(|refusal| {
            matches!(refusal, RekeyRefusal::Controller { error, .. }
                if error.code_str() == "ERR_INVALID_PUBLIC_KEY")
        })
        .expect("the invalid key is listed");
    assert_eq!(
        collision < invalid_key,
        low < bytes(invalid, "input_hex"),
        "{refusals:?}"
    );
    let mut reversed = ids;
    reversed.reverse();
    assert_eq!(
        format!("{refusals:?}"),
        format!(
            "{:?}",
            rekey.account_table(reversed, SORA).expect_err("refused")
        )
    );

    // A keyed store lists a repeated key and a key outside the table.
    let table = rekey
        .account_table([bytes(positive, "retired_id_hex")], SORA)
        .expect("a table");
    let rows = vec![
        (bytes(positive, "retired_id_hex"), 1),
        (bytes(positive, "retired_id_hex"), 2),
        (first.clone(), 4),
    ];
    let refusals = table.rekey_account_keyed(rows, Ok).expect_err("refused");
    assert_eq!(refusals.len(), 2, "{refusals:?}");
    assert!(refusals.iter().any(|refusal| matches!(
        refusal,
        RekeyRefusal::DuplicateKey { retired } if *retired == bytes(positive, "retired_id_hex")
    )));
    assert!(refusals.iter().any(|refusal| matches!(
        refusal,
        RekeyRefusal::NotInAccountTable { retired } if *retired == first
    )));
}

/// Review finding 6: two derived rows whose different predecessor fields
/// carry the same adopted fields map two old IDs to one protocol ID. Before,
/// each store was rebuilt through `R` alone, so asset rows with different
/// definitions, faucet rows with different semantic hashes and rows in
/// separate stores each succeeded. Now every public entry refuses: the
/// account table lists the collision, and a table built without one of the
/// two refuses every store that names it.
#[test]
fn colliding_derived_rows_refuse_every_public_entry() {
    let root = vectors();
    let positive = bytes(&list(&root, "positive")[0], "retired_id_hex");
    let (rekey, first, second) = colliding_derived_rows();

    let refusals = rekey
        .account_table([first.clone(), second.clone(), positive.clone()], SORA)
        .expect_err("the collision refuses the table");
    assert!(
        matches!(refusals.as_slice(), [RekeyRefusal::Collision { .. }]),
        "{refusals:?}"
    );

    let table = rekey
        .account_table([first.clone(), positive.clone()], SORA)
        .expect("a table without the second");
    // Asset rows of different definitions.
    let assets = vec![
        ((first.clone(), "xor#sora"), 1_u32),
        ((second.clone(), "val#sora"), 2),
    ];
    assert!(matches!(
        table.rekey_account_part_keyed(assets, Ok).expect_err("refused").as_slice(),
        [RekeyRefusal::NotInAccountTable { retired }] if *retired == second
    ));
    // Separate stores.
    assert!(table.rekey_account_keyed([(first.clone(), ())], Ok).is_ok());
    assert!(matches!(
        table.rekey_account_keyed([(second.clone(), ())], Ok).expect_err("refused").as_slice(),
        [RekeyRefusal::NotInAccountTable { retired }] if *retired == second
    ));
    // Faucet markers with different semantic hashes: see
    // `faucet::tests::colliding_derived_authorities_refuse_the_markers`.
}

/// Two derived rows with different predecessor fields and the same adopted
/// fields, entered in `D`: two old IDs with one new ID.
pub(super) fn colliding_derived_rows() -> (AdoptionRekey, Vec<u8>, Vec<u8>) {
    let root = vectors();
    let entry = &list(&root, "derived")[0];
    let domain = domain_of(entry);
    let fields = fields_of(entry);
    let mut other_fields = fields.clone();
    other_fields[0][0] ^= 1;
    let mut rekey = AdoptionRekey::new();
    let mut insert = |predecessor_fields: Vec<Vec<u8>>| {
        rekey
            .insert_derived(DerivedRow {
                domain,
                predecessor: PredecessorDerivation::NonSigningKey(predecessor_fields),
                fields: fields.clone(),
                stored: None,
            })
            .expect("enters")
    };
    let first = insert(fields.clone());
    let second = insert(other_fields);
    assert_ne!(first, second);
    assert_eq!(rekey.rekey(&first), rekey.rekey(&second));
    (rekey, first, second)
}

/// Review finding 6: the checkpoint reader maps every account nested in a
/// stored value through the table; a nested account the table lacks refuses,
/// and refusals are listed in the same order whatever the input order.
#[test]
fn nested_account_fields_map_through_the_table() {
    let root = vectors();
    let positives = list(&root, "positive");
    let ids: Vec<Vec<u8>> = positives[..3]
        .iter()
        .map(|entry| bytes(entry, "retired_id_hex"))
        .collect();
    let outside = bytes(&positives[3], "retired_id_hex");
    let table = AdoptionRekey::new()
        .account_table(ids.clone(), SORA)
        .expect("a table");
    let map_nested = |nested: Vec<Vec<u8>>| -> Result<Vec<AccountIdBytes>, Vec<RekeyRefusal>> {
        let mut refusals = Vec::new();
        let mapped = nested
            .iter()
            .filter_map(|retired| {
                table
                    .new_id(retired)
                    .map_err(|refusal| refusals.push(refusal))
                    .ok()
            })
            .collect();
        if refusals.is_empty() {
            Ok(mapped)
        } else {
            Err(refusals)
        }
    };
    let rows = vec![
        (ids[0].clone(), vec![ids[1].clone(), ids[2].clone()]),
        (ids[1].clone(), vec![]),
    ];
    let rebuilt = table.rekey_account_keyed(rows, map_nested).expect("maps");
    let new = |retired: &[u8]| table.new_id(retired).expect("in the table");
    assert_eq!(rebuilt[&new(&ids[0])], vec![new(&ids[1]), new(&ids[2])]);
    assert!(rebuilt[&new(&ids[1])].is_empty());

    let rows = vec![
        (ids[0].clone(), vec![outside.clone()]),
        (outside.clone(), vec![]),
        (ids[2].clone(), vec![ids[0].clone(), outside.clone()]),
        (ids[0].clone(), vec![]),
    ];
    let refusals = table
        .rekey_account_keyed(rows.clone(), map_nested)
        .expect_err("refused");
    assert_eq!(refusals.len(), 3, "{refusals:?}");
    assert!(refusals.iter().all(|refusal| matches!(
        refusal,
        RekeyRefusal::NotInAccountTable { retired } if *retired == outside
    )));
    for order in [rows.iter().rev().cloned().collect::<Vec<_>>(), {
        let mut rotated = rows.clone();
        rotated.rotate_left(1);
        rotated
    }] {
        assert_eq!(
            format!(
                "{:?}",
                table
                    .rekey_account_keyed(order, map_nested)
                    .expect_err("refused")
            ),
            format!("{refusals:?}")
        );
    }
}

/// Review finding 7 (section 9.3.3, I6; open item 45): an account whose policy
/// encodes above the stored bound is not imported. The account table refuses
/// it and lists it with its encoded length; it measures the policy before it
/// renders the literal, so the refusal costs no quadratic conversion.
#[test]
fn an_oversize_policy_refuses_adoption_with_its_length() {
    // Construct predecessor bytes directly. Section 7.1 admits fifty
    // ML-DSA-87 members, then refuses the fifty-first at construction.
    let algorithm = Algorithm::MlDsa87;
    let curve = CurveId::from_algorithm(algorithm).as_u8();
    let mut keys: Vec<_> = (1..=51)
        .map(|seed| seeded_key(algorithm, seed).to_bytes().1.to_vec())
        .collect();
    keys.sort_unstable();
    let members: Vec<_> = keys.iter().map(|key| (curve, 1, key.as_slice())).collect();
    let fits = retired_multisig(1, 1, &members[..50]);
    let controller = predecessor_controller(&fits).expect("largest homogeneous policy");
    let policy = controller.multisig_policy().expect("multisig controller");
    assert_eq!(policy.canonical_encoded_len(), 260_066);

    let retired = retired_multisig(1, 1, &members);
    let length = policy.canonical_encoded_len() + 5_201;
    assert_eq!(
        predecessor_controller(&retired),
        Err(PredecessorAddressError::InvalidMultisigPolicy(
            MultisigPolicyError::PolicyTooLarge {
                encoded_bytes: length,
                max_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
            },
        ))
    );
    let root = vectors();
    let positive = bytes(&list(&root, "positive")[0], "retired_id_hex");
    let refusals = AdoptionRekey::new()
        .account_table([positive.clone(), retired.clone()], SORA)
        .expect_err("refused");
    assert!(
        matches!(
            refusals.as_slice(),
            [RekeyRefusal::OversizePolicy { retired: named, encoded_len }]
                if *named == retired && *encoded_len == length
        ),
        "{refusals:?}"
    );
    assert!(refusals[0].to_string().contains(&length.to_string()));
    // Every other account still maps.
    assert!(AdoptionRekey::new().account_table([positive], SORA).is_ok());
}

#[test]
fn asset_keyed_tables_map_the_account_and_keep_the_rest() {
    let root = vectors();
    let rekey = AdoptionRekey::new();
    let account = bytes(&list(&root, "positive")[0], "retired_id_hex");
    let other = bytes(&list(&root, "positive")[1], "retired_id_hex");
    let table = rekey
        .account_table([account.clone(), other.clone()], SORA)
        .expect("a table");
    let rows = vec![
        ((account.clone(), "xor#sora"), 10_u32),
        ((account.clone(), "val#sora"), 20),
        ((other.clone(), "xor#sora"), 30),
    ];
    let rebuilt = table.rekey_account_part_keyed(rows, Ok).expect("maps");
    let new_account = rekey.rekey(&account).expect("maps");
    assert_eq!(rebuilt[&(new_account, "xor#sora")], 10);
    assert_eq!(rebuilt[&(new_account, "val#sora")], 20);
    assert_eq!(
        rebuilt[&(rekey.rekey(&other).expect("maps"), "xor#sora")],
        30
    );
    let duplicate = vec![
        ((account.clone(), "xor#sora"), 1),
        ((account, "xor#sora"), 2),
    ];
    assert!(matches!(
        table
            .rekey_account_part_keyed(duplicate, Ok)
            .expect_err("repeats")
            .as_slice(),
        [RekeyRefusal::DuplicateKey { .. }]
    ));
}

#[test]
fn the_account_table_lists_literals_classes_and_derivations() {
    let root = vectors();
    let rekey = rekey_with_derived(&root);
    let entries: Vec<&Value> = list(&root, "positive")
        .iter()
        .chain(list(&root, "derived"))
        .collect();
    // An ID occurs many times in State; T lists it once.
    let ids = entries.iter().flat_map(|entry| {
        [
            bytes(entry, "retired_id_hex"),
            bytes(entry, "retired_id_hex"),
        ]
    });
    let table = rekey.account_table(ids, SORA).expect("maps");
    let table = table.rows();
    assert_eq!(table.len(), entries.len());
    let by_retired: BTreeMap<&[u8], &RekeyTableRow> = table
        .iter()
        .map(|row| (row.retired.as_slice(), row))
        .collect();
    for entry in entries {
        let case = text(entry, "case_id");
        let row = by_retired[bytes(entry, "retired_id_hex").as_slice()];
        assert_eq!(
            row.retired_i105,
            nested(entry, "retired_i105", "sora"),
            "{case}"
        );
        assert_eq!(row.new_i105, nested(entry, "new_i105", "sora"), "{case}");
        assert_eq!(row.new_id, new_id(entry), "{case}");
        assert_eq!(row.class, row.new_id.class(), "{case}");
        match &row.derived {
            Some(derived) => {
                assert_eq!(derived.domain.owner(), text(entry, "owner"), "{case}");
                assert_eq!(derived.fields, fields_of(entry), "{case}");
                assert_eq!(row.class, AccountClass::Protocol, "{case}");
            }
            None => assert_ne!(row.class, AccountClass::Protocol, "{case}"),
        }
    }
    let new_ids: Vec<_> = table.iter().map(|row| row.new_id).collect();
    let mut sorted = new_ids.clone();
    sorted.sort();
    assert_eq!(new_ids, sorted);
}

#[test]
fn refusal_categories_use_the_vector_names() {
    for (category, name) in [
        (
            RetiredRefusalCategory::NonCanonicalEncoding,
            "non_canonical_encoding",
        ),
        (RetiredRefusalCategory::InvalidKey, "invalid_key"),
        (RetiredRefusalCategory::UnassignedCurve, "unassigned_curve"),
        (
            RetiredRefusalCategory::InvalidMultisigPolicy,
            "invalid_multisig_policy",
        ),
        (
            RetiredRefusalCategory::MalformedLiteral,
            "malformed_literal",
        ),
        (RetiredRefusalCategory::BadChecksum, "bad_checksum"),
        (RetiredRefusalCategory::WrongNetwork, "wrong_network"),
        (
            RetiredRefusalCategory::CommitmentFormLiteral,
            "commitment_form_literal",
        ),
    ] {
        assert_eq!(category.as_str(), name);
    }
    assert_eq!(
        RetiredRefusalCategory::of(&PredecessorAddressError::DecodeResourceLimit),
        RetiredRefusalCategory::ResourceLimit
    );
}

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../fixtures/account/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    norito::json::from_str(&text).expect("the fixture parses")
}

/// `R` over the 21 retired-layout inputs of `fixtures/account/` that the
/// re-keying vectors are built from (open item 31): each maps to its
/// controller's commitment, and the fixtures' refused inputs stay refused.
#[test]
fn r_maps_the_retired_layout_fixture_inputs() {
    let addresses = fixture("address_vectors.json");
    let cases = addresses.get("cases").expect("cases");
    let wire = fixture("multisig_wire_v1.json");
    let mut inputs: Vec<(String, Vec<u8>, String)> = Vec::new();
    for entry in list(cases, "positive") {
        let encodings = entry.get("encodings").expect("encodings");
        inputs.push((
            text(entry, "case_id").to_owned(),
            hex::decode(text(encodings, "canonical_hex").trim_start_matches("0x")).expect("hex"),
            nested(encodings, "i105", "string").to_owned(),
        ));
    }
    for entry in list(&wire, "positive") {
        inputs.push((
            text(entry, "name").to_owned(),
            bytes(entry, "canonical_address_hex"),
            text(entry, "i105").to_owned(),
        ));
    }
    assert_eq!(inputs.len(), 21);
    for (case, retired, literal) in inputs {
        let rekeyed =
            rekey_controller_id(&retired).unwrap_or_else(|error| panic!("{case}: {error}"));
        assert_eq!(
            commitment_of_controller(&retired_controller(&retired).expect(&case)),
            Ok(rekeyed),
            "{case}"
        );
        assert_eq!(
            decode_retired_literal(&literal, SORA).expect(&case),
            retired,
            "{case}"
        );
    }

    for entry in list(cases, "negative") {
        let case = text(entry, "case_id");
        let input = text(entry, "input");
        match text(entry, "format") {
            "i105" => {
                decode_retired_literal(input, SORA).expect_err(case);
            }
            _ => {
                if let Ok(raw) = hex::decode(input.trim_start_matches("0x")) {
                    rekey_controller_id(&raw).expect_err(case);
                }
            }
        }
    }
}

#[test]
fn refusals_name_their_inputs() {
    let domain = protocol_domains::ESCROW_CUSTODY;
    assert_eq!(domain_text(&domain), "iroha-native-asset-escrow-v1");
    let unregistered = RekeyRefusal::UnregisteredDomain { domain }.to_string();
    assert!(
        unregistered.contains("iroha-native-asset-escrow-v1"),
        "{unregistered}"
    );
    let duplicate = RekeyRefusal::DuplicateKey {
        retired: vec![0x02, 0xab],
    }
    .to_string();
    assert!(duplicate.contains("02ab"), "{duplicate}");
    let controller = RekeyRefusal::Controller {
        retired: vec![0x0a],
        error: PredecessorAddressError::InvalidPublicKey,
    }
    .to_string();
    assert!(controller.starts_with("account 0a "), "{controller}");
}

/// The commitment function the mapping uses is section 3's: each positive
/// vector's ID is its header and curve, then the digest of the section 3.2
/// preimage built from the controller, whose length the vector records (and
/// its bytes, where the vector prints them), whatever `AccountId` embeds
/// before the flip.
#[test]
fn commitment_of_controller_is_the_section_3_commitment() {
    use iroha_data_model::account::commitment::{multisig_preimage, single_key_preimage};

    let root = vectors();
    let mut printed = 0;
    for entry in list(&root, "positive") {
        let case = text(entry, "case_id");
        let retired = bytes(entry, "retired_id_hex");
        let controller = retired_controller(&retired).expect(case);
        let committed = commitment_of_controller(&controller).expect(case);
        assert_eq!(committed, new_id(entry), "{case}");
        let preimage = match &controller {
            AccountController::Single(key) => {
                let (algorithm, payload) = key.to_bytes();
                assert_eq!(
                    AccountIdBytes::single_key(algorithm, payload),
                    Ok(committed),
                    "{case}"
                );
                assert_eq!(committed.class(), AccountClass::SingleKey, "{case}");
                single_key_preimage(algorithm, payload).expect(case)
            }
            AccountController::Multisig(policy) => {
                assert_eq!(committed.class(), AccountClass::Multisig, "{case}");
                assert_eq!(committed.as_bytes()[1], 0, "{case}");
                let members: Vec<CommitmentMember<'_>> = policy
                    .members()
                    .iter()
                    .map(|member| {
                        let (algorithm, payload) = member.public_key().to_bytes();
                        CommitmentMember::new(algorithm, payload, member.weight())
                    })
                    .collect();
                multisig_preimage(policy.version(), policy.threshold(), &members).expect(case)
            }
        };
        assert_eq!(committed.as_bytes()[0], preimage[0], "{case}");
        assert_eq!(
            committed.as_bytes()[2..],
            commitment_digest(&preimage),
            "{case}"
        );
        let recorded_len = entry
            .get("preimage_len")
            .and_then(Value::as_u64)
            .expect("`preimage_len`");
        assert_eq!(preimage.len() as u64, recorded_len, "{case}");
        if entry.get("preimage_hex").and_then(Value::as_str).is_some() {
            assert_eq!(preimage, bytes(entry, "preimage_hex"), "{case}");
            printed += 1;
        }
    }
    assert_eq!(printed, 18);
}

/// Retired single-key ID bytes as the retired layout writes them
/// (`account_structure.md` §2.3): header `0x02`, then tag `0x00`, the curve
/// byte and a one-byte length when the key fits one, otherwise tag `0x02`, the
/// curve byte and a two-byte length, then the key.
fn retired_single(curve: u8, key: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x02];
    match u8::try_from(key.len()) {
        Ok(length) => bytes.extend_from_slice(&[0x00, curve, length]),
        Err(_) => {
            let length = u16::try_from(key.len()).expect("a key length fits two bytes");
            bytes.extend_from_slice(&[0x02, curve]);
            bytes.extend_from_slice(&length.to_be_bytes());
        }
    }
    bytes.extend_from_slice(key);
    bytes
}

/// Retired multisig ID bytes as the retired layout writes them: header `0x0A`,
/// tag `0x01`, the policy version, threshold and member count, then each
/// member's curve byte, weight, key length and key, in the order given.
pub(super) fn retired_multisig(
    version: u8,
    threshold: u16,
    members: &[(u8, u16, &[u8])],
) -> Vec<u8> {
    let count = u16::try_from(members.len()).expect("a member count fits two bytes");
    let mut bytes = vec![0x0A, 0x01, version];
    bytes.extend_from_slice(&threshold.to_be_bytes());
    bytes.extend_from_slice(&count.to_be_bytes());
    for (curve, weight, key) in members {
        let length = u16::try_from(key.len()).expect("a key length fits two bytes");
        bytes.push(*curve);
        bytes.extend_from_slice(&weight.to_be_bytes());
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(key);
    }
    bytes
}

/// A deterministic key of `algorithm`.
fn seeded_key(algorithm: Algorithm, seed: u8) -> iroha_crypto::PublicKey {
    iroha_crypto::KeyPair::from_seed(vec![seed; 32], algorithm)
        .public_key()
        .clone()
}

/// `R` is total over the single keys the retired layout encodes, enumerated
/// from its curve registry (`CurveId: TryFrom<u8>` over every byte) rather
/// than from a list: every admitted curve names one algorithm and back, a key
/// of each maps to `AccountIdBytes::single_key` of that algorithm under the
/// short or extended length form its size selects, its literal reads back and
/// the version 1 claim path pays that ID. Every other curve byte is refused as
/// an unassigned curve, as a single key and as a multisig member.
#[test]
fn r_is_total_over_every_curve_the_retired_layout_admits() {
    let mut admitted = Vec::new();
    for byte in 0..=u8::MAX {
        let Ok(curve) = CurveId::try_from(byte) else {
            for retired in [
                retired_single(byte, &[0x11; 32]),
                retired_multisig(1, 1, &[(byte, 1, &[0x11_u8; 32][..])]),
            ] {
                let refused = rekey_controller_id(&retired).expect_err("an unassigned curve");
                assert_eq!(refused.code_str(), "ERR_UNKNOWN_CURVE", "curve {byte:#04x}");
                assert_eq!(
                    RetiredRefusalCategory::of(&refused),
                    RetiredRefusalCategory::UnassignedCurve,
                    "curve {byte:#04x}"
                );
            }
            continue;
        };
        let algorithm = curve
            .try_algorithm()
            .unwrap_or_else(|| panic!("curve {byte:#04x} names no algorithm"));
        assert_eq!(
            CurveId::from_algorithm(algorithm).as_u8(),
            byte,
            "{algorithm}"
        );
        assert!(
            !admitted.contains(&algorithm),
            "{algorithm} has two curve bytes"
        );
        admitted.push(algorithm);

        let key = seeded_key(algorithm, byte);
        let (_, payload) = key.to_bytes();
        let retired = retired_single(byte, payload);
        assert_eq!(retired[1], if payload.len() <= 255 { 0x00 } else { 0x02 });
        let expected = AccountIdBytes::single_key(algorithm, payload).expect("a single key");
        let rekeyed =
            rekey_controller_id(&retired).unwrap_or_else(|error| panic!("{algorithm}: {error}"));
        assert_eq!(rekeyed, expected, "{algorithm}");
        assert_eq!(rekeyed.class(), AccountClass::SingleKey, "{algorithm}");
        assert_eq!(rekeyed.as_bytes()[1], byte, "{algorithm}");
        assert_eq!(
            retired_controller(&retired).expect("decodes"),
            AccountController::Single(key.clone()),
            "{algorithm}"
        );
        let literal = retired_literal(&retired, SORA).expect("encodes");
        assert_eq!(
            decode_retired_literal(&literal, SORA).expect("reads back"),
            retired,
            "{algorithm}"
        );
        match sora2_claim::resolve_recipient(
            sora2_claim::ClaimRemarkVersion::V1,
            &literal,
            &AdoptionRekey::new(),
        ) {
            Ok(sora2_claim::ResolvedRecipient {
                retired: Some(read),
                recipient: sora2_claim::ClaimRecipient::SingleKey(id),
            }) => {
                assert_eq!(read, retired, "{algorithm}");
                assert_eq!(id, expected, "{algorithm}");
            }
            other => panic!("{algorithm}: {other:?}"),
        }

        // A key that fits a one-byte length has no extended spelling.
        if let Ok(length) = u8::try_from(payload.len()) {
            let mut extended = vec![0x02, 0x02, byte, 0x00, length];
            extended.extend_from_slice(payload);
            let refused = rekey_controller_id(&extended).expect_err("non-canonical");
            assert_eq!(refused.code_str(), "ERR_INVALID_LENGTH", "{algorithm}");
            assert_eq!(
                RetiredRefusalCategory::of(&refused),
                RetiredRefusalCategory::NonCanonicalEncoding,
                "{algorithm}"
            );
        }
    }
    let mut every = Algorithm::ALL.to_vec();
    every.sort();
    admitted.sort();
    assert_eq!(admitted, every);
}

/// `R` is total over the multisig policies the retired layout encodes: a
/// policy with a member of every admitted curve (short and extended keys, in
/// canonical member order) maps to the section 3.2 commitment of its policy,
/// and the version 1 claim path pays that ID with the policy to register. Each
/// policy rule the retired decoder applied refuses with its typed error.
#[test]
fn r_is_total_over_multisig_policies_and_refuses_each_policy_rule() {
    let members: Vec<MultisigMember> = Algorithm::ALL
        .iter()
        .zip(1_u16..)
        .map(|(&algorithm, weight)| {
            MultisigMember::new(seeded_key(algorithm, 0x40), weight).expect("a member")
        })
        .collect();
    let total: u16 = (1..=u16::try_from(Algorithm::ALL.len()).expect("fits")).sum();
    for threshold in [1, total] {
        let policy = MultisigPolicy::new(threshold, members.clone()).expect("a policy");
        let encoded: Vec<(u8, u16, Vec<u8>)> = policy
            .members()
            .iter()
            .map(|member| {
                let (algorithm, key) = member.public_key().to_bytes();
                (
                    CurveId::from_algorithm(algorithm).as_u8(),
                    member.weight(),
                    key.to_vec(),
                )
            })
            .collect();
        let borrowed: Vec<(u8, u16, &[u8])> = encoded
            .iter()
            .map(|(curve, weight, key)| (*curve, *weight, key.as_slice()))
            .collect();
        let retired = retired_multisig(1, threshold, &borrowed);
        let committed = commitment_of_controller(&AccountController::Multisig(policy.clone()))
            .expect("a commitment");
        assert_eq!(rekey_controller_id(&retired).expect("maps"), committed);
        assert_eq!(committed.class(), AccountClass::Multisig);
        assert_eq!(
            retired_controller(&retired).expect("decodes"),
            AccountController::Multisig(policy.clone())
        );
        let literal = retired_literal(&retired, SORA).expect("encodes");
        match sora2_claim::resolve_recipient(
            sora2_claim::ClaimRemarkVersion::V1,
            &literal,
            &AdoptionRekey::new(),
        ) {
            Ok(sora2_claim::ResolvedRecipient {
                recipient:
                    sora2_claim::ClaimRecipient::Multisig {
                        id,
                        policy: Some(paid),
                    },
                ..
            }) => {
                assert_eq!(id, committed);
                assert_eq!(paid, policy);
            }
            other => panic!("threshold {threshold}: {other:?}"),
        }

        if threshold != total {
            continue;
        }
        let ed25519 = |seed: u8| {
            let key = seeded_key(Algorithm::Ed25519, seed);
            key.to_bytes().1.to_vec()
        };
        let (low, high) = {
            let (a, b) = (ed25519(1), ed25519(2));
            if a < b { (a, b) } else { (b, a) }
        };
        let refusals: [(&str, Vec<u8>, &str); 8] = [
            (
                "threshold above the total weight",
                retired_multisig(1, total + 1, &borrowed),
                "ThresholdExceedsTotal",
            ),
            (
                "zero threshold",
                retired_multisig(1, 0, &borrowed),
                "ZeroThreshold",
            ),
            (
                "policy version 0",
                retired_multisig(0, 1, &borrowed),
                "UnsupportedVersion",
            ),
            (
                "policy version 2",
                retired_multisig(2, 1, &borrowed),
                "UnsupportedVersion",
            ),
            ("no members", retired_multisig(1, 1, &[]), "EmptyMembers"),
            (
                "zero weight",
                retired_multisig(
                    1,
                    1,
                    &[(0x01, 0, low.as_slice()), (0x01, 1, high.as_slice())],
                ),
                "MemberWeightZero",
            ),
            (
                "duplicate member",
                retired_multisig(
                    1,
                    1,
                    &[(0x01, 1, low.as_slice()), (0x01, 1, low.as_slice())],
                ),
                "DuplicateMember",
            ),
            (
                "members out of canonical order",
                retired_multisig(
                    1,
                    1,
                    &[(0x01, 1, high.as_slice()), (0x01, 1, low.as_slice())],
                ),
                "NonCanonicalMemberOrder",
            ),
        ];
        for (case, retired, rule) in refusals {
            let refused = rekey_controller_id(&retired).expect_err(case);
            assert_eq!(refused.code_str(), "ERR_INVALID_MULTISIG_POLICY", "{case}");
            assert!(format!("{refused:?}").contains(rule), "{case}: {refused:?}");
            assert_eq!(
                RetiredRefusalCategory::of(&refused),
                RetiredRefusalCategory::InvalidMultisigPolicy,
                "{case}"
            );
            // The literal decoder applies the same rules, so no literal of
            // these bytes exists for a claim to carry.
            assert!(retired_literal(&retired, SORA).is_err(), "{case}");
        }
    }
}

/// Every header byte and every controller tag other than the retired layout's
/// own is refused with a typed error, and only the header that names the
/// payload's class maps. A header with the commitment form's class 2 or
/// normalization version 2 is a commitment-form literal, every other refusal a
/// non-canonical encoding, as the retired header check orders them.
#[test]
fn r_refuses_every_other_header_and_controller_tag() {
    let key = seeded_key(Algorithm::Ed25519, 9);
    let (_, payload) = key.to_bytes();
    let single = retired_single(0x01, payload);
    let multisig = retired_multisig(1, 1, &[(0x01, 1, payload)]);
    for header in 0..=u8::MAX {
        for (class_header, base) in [(0x02_u8, &single), (0x0A, &multisig)] {
            let mut bytes = base.clone();
            bytes[0] = header;
            match rekey_controller_id(&bytes) {
                Ok(id) => {
                    assert_eq!(header, class_header, "header {header:#04x}");
                    assert_eq!(rekey_controller_id(base).expect("maps"), id);
                }
                Err(error) => {
                    assert_ne!(header, class_header, "header {header:#04x}: {error}");
                    let class = (header >> 3) & 0b11;
                    let commitment_form = header & 1 == 0
                        && (class == 2
                            || (class < 2 && header >> 5 == 0 && (header >> 1) & 0b11 == 2));
                    let expected = if commitment_form {
                        RetiredRefusalCategory::CommitmentFormLiteral
                    } else {
                        RetiredRefusalCategory::NonCanonicalEncoding
                    };
                    assert_eq!(
                        RetiredRefusalCategory::of(&error),
                        expected,
                        "header {header:#04x}: {error}"
                    );
                }
            }
        }
    }
    for tag in 0..=u8::MAX {
        for (class_tag, base) in [(0x00_u8, &single), (0x01, &multisig)] {
            let mut bytes = base.clone();
            bytes[1] = tag;
            match rekey_controller_id(&bytes) {
                Ok(_) => assert_eq!(tag, class_tag, "tag {tag:#04x}"),
                Err(error) => {
                    assert_ne!(tag, class_tag, "tag {tag:#04x}: {error}");
                    if tag > 0x02 {
                        assert_eq!(error.code_str(), "ERR_UNKNOWN_CONTROLLER_TAG", "{tag:#04x}");
                    }
                }
            }
        }
    }
}

/// Retired ID bytes that are not an ID, built at random from a fixed seed
/// around the layout's fields, and every truncation and byte change of the
/// vectors' IDs: each is refused with a typed error or maps to its
/// controller's commitment, and nothing panics.
#[test]
fn malformed_retired_bytes_refuse_with_typed_errors() {
    fn check(bytes: &[u8]) {
        match rekey_controller_id(bytes) {
            Ok(id) => {
                let controller = retired_controller(bytes).expect("a mapped ID decodes");
                assert_eq!(commitment_of_controller(&controller), Ok(id));
            }
            Err(error) => {
                assert!(error.code_str().starts_with("ERR_"), "{error}");
                assert!(!RetiredRefusalCategory::of(&error).as_str().is_empty());
                // A refusal is the decoder's, or the canonical-encoding check
                // of a decodable input.
                assert!(
                    retired_controller(bytes).is_err()
                        || error.code_str() == "ERR_UNSUPPORTED_ADDRESS_FORMAT",
                    "{error}"
                );
            }
        }
    }
    // xorshift64*: a fixed, platform-independent sequence.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let low_byte = |value: u64| value.to_le_bytes()[0];
    let pick = |value: u64, len: usize| {
        usize::try_from(value % u64::try_from(len).expect("a small length"))
            .expect("an index below a small length")
    };
    let curves = [
        0x00_u8, 0x01, 0x02, 0x03, 0x04, 0x05, 0x0A, 0x0F, 0x10, 0x11, 0x12, 0xFF,
    ];
    for _ in 0..4_000 {
        let draw = next();
        let headers = [0x02_u8, 0x0A, 0x04, 0x0C, low_byte(draw >> 8)];
        let tags = [0x00_u8, 0x01, 0x02, low_byte(draw >> 16)];
        let mut bytes = vec![
            headers[pick(draw, headers.len())],
            tags[pick(draw >> 3, tags.len())],
            curves[pick(draw >> 24, curves.len())],
        ];
        let length = pick(next(), 300);
        bytes.extend((0..length).map(|_| low_byte(next())));
        if length > 0 && draw & 1 == 1 {
            // A length byte that matches the rest.
            bytes[3] = u8::try_from(length - 1).unwrap_or(u8::MAX);
        }
        check(&bytes);
    }
    let root = vectors();
    for entry in list(&root, "positive").iter().chain(list(&root, "derived")) {
        let retired = bytes(entry, "retired_id_hex");
        let step = (retired.len() / 64).max(1);
        for cut in (0..retired.len()).step_by(step) {
            check(&retired[..cut]);
        }
        for position in (0..retired.len()).step_by(step) {
            for flip in [0x01_u8, 0x80, 0xFF] {
                let mut changed = retired.clone();
                changed[position] ^= flip;
                check(&changed);
            }
        }
        let mut longer = retired.clone();
        longer.push(0);
        check(&longer);
    }
}
