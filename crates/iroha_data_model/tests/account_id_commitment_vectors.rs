//! Account ID commitment vectors (`fixtures/account/id_commitment_vectors.json`,
//! `specs/account_id_commitment.md` section 10) against the commitment module,
//! the witness views and the account IDs, which are the commitments.

use std::{path::Path, str::FromStr};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PublicKey, SignatureOf};
use iroha_data_model::{
    NetworkId,
    account::{
        AccountAddress, AccountAddressError, AccountAlgorithmError, AccountClass,
        AccountController, AccountId, AccountIdBytes, AccountIdBytesError, AccountIdParseError,
        AuthorityWitness, AuthorityWitnessMember, AuthorityWitnessPolicy, CommitmentInputError,
        CommitmentMember, MultisigMember, MultisigPolicy, WitnessStructureError, commitment,
        curve::CurveId, protocol_domains,
    },
    block::BlockHeader,
    bond::bond_vault_account_id,
    sccp::escrow::{sccp_route_escrow_account_id_v1, sccp_taira_xor_asset_definition_id},
    transaction::{
        FeePaymentIntent,
        signed::{MultisigSignature, MultisigSignatures, SignedTransaction, TransactionBuilder},
    },
};
use norito::json::Value;

const SORA: u16 = 0x02F1;
const TEST: u16 = 0x0171;

fn read_fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/account")
        .join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} must read: {error}", path.display()));
    norito::json::from_str(&text).expect("fixture must parse")
}

fn vectors() -> Value {
    read_fixture("id_commitment_vectors.json")
}

fn test_network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
        b"account-id-commitment-network",
    )))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("fixture entry lacks `{key}`"))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    field(value, key)
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` is not a string"))
}

fn number(value: &Value, key: &str) -> u64 {
    field(value, key)
        .as_u64()
        .unwrap_or_else(|| panic!("`{key}` is not a number"))
}

fn hex_bytes(value: &Value, key: &str) -> Vec<u8> {
    hex::decode(text(value, key)).unwrap_or_else(|error| panic!("`{key}` is not hex: {error}"))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    field(value, key)
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` is not a list"))
}

fn case<'a>(root: &'a Value, set: &str, case_id: &str) -> &'a Value {
    list(root, set)
        .iter()
        .find(|entry| text(entry, "case_id") == case_id)
        .unwrap_or_else(|| panic!("no {set} case {case_id}"))
}

fn algorithm(value: &Value) -> Algorithm {
    Algorithm::from_str(text(value, "algorithm")).expect("canonical algorithm name")
}

fn class(name: &str) -> AccountClass {
    match name {
        "single" => AccountClass::SingleKey,
        "multisig" => AccountClass::Multisig,
        "protocol" => AccountClass::Protocol,
        other => panic!("unknown class {other}"),
    }
}

fn id_of(entry: &Value) -> AccountIdBytes {
    AccountIdBytes::parse(&hex_bytes(entry, "id_hex")).expect("positive ID parses")
}

/// Members of a fixture multisig controller, in fixture order.
fn witness_members(controller: &Value) -> Vec<AuthorityWitnessMember> {
    list(controller, "members")
        .iter()
        .map(|member| {
            AuthorityWitnessMember::new(
                algorithm(member),
                hex_bytes(member, "public_key_hex"),
                u16::try_from(number(member, "weight")).unwrap(),
            )
        })
        .collect()
}

fn witness_of(entry: &Value) -> AuthorityWitness {
    let controller = field(entry, "controller");
    match text(controller, "kind") {
        "single" => AuthorityWitness::single(
            algorithm(controller),
            hex_bytes(controller, "public_key_hex"),
        ),
        "multisig" => AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
            u8::try_from(number(controller, "version")).unwrap(),
            u16::try_from(number(controller, "threshold")).unwrap(),
            witness_members(controller),
        )),
        other => panic!("unknown controller kind {other}"),
    }
}

/// Today's controller for a fixture controller; every key decodes in a
/// default-feature build.
fn controller_of(entry: &Value) -> AccountController {
    let controller = field(entry, "controller");
    let key = |value: &Value| {
        PublicKey::from_bytes(algorithm(value), &hex_bytes(value, "public_key_hex"))
            .unwrap_or_else(|error| panic!("{} key decodes: {error}", text(entry, "case_id")))
    };
    match text(controller, "kind") {
        "single" => AccountController::single(key(controller)),
        "multisig" => {
            let members = list(controller, "members")
                .iter()
                .map(|member| {
                    MultisigMember::new(
                        key(member),
                        u16::try_from(number(member, "weight")).unwrap(),
                    )
                    .unwrap()
                })
                .collect();
            let threshold = u16::try_from(number(controller, "threshold")).unwrap();
            AccountController::multisig(MultisigPolicy::new(threshold, members).unwrap())
        }
        other => panic!("unknown controller kind {other}"),
    }
}

#[test]
fn check_values_pin_the_parameter_block() {
    let root = vectors();
    let commitment_section = field(&root, "commitment");
    assert_eq!(
        text(commitment_section, "personalization_ascii").as_bytes(),
        commitment::ACCOUNT_ID_PERSONALIZATION
    );
    for check in list(commitment_section, "check_values") {
        let digest = commitment::commitment_digest(&hex_bytes(check, "input_hex"));
        let expected = hex_bytes(check, "digest_hex");
        match number(check, "digest_len") {
            48 => assert_eq!(digest.as_slice(), expected),
            // The 32-byte output must never appear; it is not a prefix either.
            32 => assert_ne!(&digest[..32], expected.as_slice()),
            other => panic!("unexpected check value length {other}"),
        }
    }
    assert_eq!(
        number(field(&root, "layout"), "id_len"),
        commitment::ACCOUNT_ID_LEN as u64
    );
}

#[test]
fn algorithm_table_is_the_curve_registry() {
    let root = vectors();
    let table = list(&root, "algorithms");
    assert_eq!(table.len(), Algorithm::ALL.len());
    for entry in table {
        let algorithm = algorithm(entry);
        let curve = u8::try_from(number(entry, "curve_id")).unwrap();
        assert_eq!(CurveId::from_algorithm(algorithm).as_u8(), curve);
        assert_eq!(
            CurveId::try_from(curve)
                .ok()
                .and_then(CurveId::try_algorithm),
            Some(algorithm)
        );
    }
}

#[test]
fn positive_vectors() {
    let root = vectors();
    for entry in list(&root, "positive") {
        let case_id = text(entry, "case_id");
        let id = id_of(entry);
        let expected_class = class(text(entry, "class"));
        assert_eq!(id.class(), expected_class, "{case_id}");

        // Text forms.
        assert_eq!(
            id.to_canonical_hex(),
            text(entry, "canonical_hex"),
            "{case_id}"
        );
        assert_eq!(
            AccountIdBytes::from_canonical_hex(text(entry, "canonical_hex")),
            Ok(id)
        );
        let i105 = field(entry, "i105");
        let sora = text(i105, "sora");
        assert_eq!(id.to_i105(SORA), sora, "{case_id}");
        assert_eq!(id.to_i105(TEST), text(i105, "test"), "{case_id}");
        assert_eq!(sora.chars().count() as u64, number(entry, "i105_chars"));
        assert_eq!(sora.len() as u64, number(entry, "i105_utf8_bytes"));
        assert_eq!(AccountIdBytes::from_i105(sora), Ok((SORA, id)));
        assert_eq!(
            AccountIdBytes::from_i105_for_discriminant(sora, SORA),
            Ok(id)
        );
        // The account ID is the commitment: its literal, address and bytes.
        let account = AccountId::from_id_bytes(id);
        assert_eq!(account.to_i105_for_discriminant(SORA).unwrap(), sora);
        assert_eq!(
            account.to_i105_for_discriminant(TEST).unwrap(),
            text(i105, "test")
        );
        assert_eq!(
            AccountAddress::from_i105_for_discriminant(sora, Some(SORA))
                .unwrap()
                .to_account_id()
                .unwrap(),
            account
        );
        assert_eq!(
            AccountAddress::from_canonical_bytes(id.as_bytes())
                .unwrap()
                .to_account_id()
                .unwrap(),
            account
        );
        assert_eq!(account.class(), expected_class, "{case_id}");

        // The digest is taken over the preimage the fixture shows.
        let preimage = hex_bytes(entry, "preimage_hex");
        assert_eq!(preimage.len() as u64, number(entry, "preimage_len"));
        assert_eq!(
            preimage[0],
            id.as_bytes()[0],
            "{case_id}: preimage starts with the header"
        );
        assert_eq!(
            commitment::commitment_digest(&preimage),
            id.digest(),
            "{case_id}"
        );

        match expected_class {
            AccountClass::SingleKey => single_key_vector(entry, id, &preimage),
            AccountClass::Multisig => multisig_vector(entry, id, &preimage),
            AccountClass::Protocol => protocol_vector(entry, &preimage),
        }
    }
}

fn single_key_vector(entry: &Value, id: AccountIdBytes, preimage: &[u8]) {
    let case_id = text(entry, "case_id");
    let controller = field(entry, "controller");
    let algorithm = algorithm(controller);
    let key = hex_bytes(controller, "public_key_hex");
    let curve = u8::try_from(number(controller, "curve_id")).unwrap();
    assert_eq!(
        commitment::single_key_preimage(algorithm, &key).unwrap(),
        preimage
    );
    assert_eq!(
        AccountIdBytes::single_key(algorithm, &key),
        Ok(id),
        "{case_id}"
    );
    assert_eq!(id.curve_id(), Some(curve));
    assert_eq!(id.single_key_algorithm(), Ok(algorithm));
    iroha_crypto::validate_public_key_structure(algorithm, &key)
        .unwrap_or_else(|error| panic!("{case_id}: structure: {error}"));

    let witness = witness_of(entry);
    assert_eq!(witness.class(), AccountClass::SingleKey);
    assert_eq!(witness.commitment_id_bytes(), Ok(id), "{case_id}");

    // The account ID is the vector ID, from the key and from the controller.
    let controller = controller_of(entry);
    assert_eq!(controller.commitment_id_bytes(), Ok(id), "{case_id}");
    let account = controller
        .account_id()
        .expect("a vector controller has live keys");
    assert_eq!(*account.id_bytes(), id, "{case_id}");
    assert_eq!(
        account,
        AccountId::new(controller.single_signatory().unwrap().clone())
    );
    let key = controller.single_signatory().unwrap();
    assert_eq!(account.bind_signer_key(key), Ok(key));
    assert_eq!(account.class(), AccountClass::SingleKey);
    assert_eq!(account.curve_id(), Some(curve));
    assert_eq!(account.single_key_algorithm(), Ok(algorithm));
    assert!(account.is_bound_to(&controller));
    assert!(witness.binds(&account), "{case_id}");
}

fn multisig_vector(entry: &Value, id: AccountIdBytes, preimage: &[u8]) {
    let case_id = text(entry, "case_id");
    let controller = field(entry, "controller");
    let version = u8::try_from(number(controller, "version")).unwrap();
    let threshold = u16::try_from(number(controller, "threshold")).unwrap();
    let owned = witness_members(controller);
    let members: Vec<CommitmentMember<'_>> = owned
        .iter()
        .map(AuthorityWitnessMember::as_commitment_member)
        .collect();
    assert_eq!(
        commitment::multisig_preimage(version, threshold, &members).unwrap(),
        preimage
    );
    assert_eq!(
        AccountIdBytes::multisig(version, threshold, &members),
        Ok(id),
        "{case_id}"
    );
    assert_eq!(id.curve_id(), None);
    assert_eq!(
        id.single_key_algorithm(),
        Err(AccountAlgorithmError::NotSingleKey)
    );
    for member in &owned {
        iroha_crypto::validate_public_key_structure(member.algorithm(), member.key())
            .unwrap_or_else(|error| panic!("{case_id}: member structure: {error}"));
    }

    let witness = witness_of(entry);
    assert_eq!(witness.commitment_id_bytes(), Ok(id), "{case_id}");

    // `MultisigPolicy::new` orders members as the fixture does.
    let controller = controller_of(entry);
    let policy = controller.multisig_policy().unwrap();
    let order: Vec<Vec<u8>> = policy
        .members()
        .iter()
        .map(|member| member.public_key().to_bytes().1.to_vec())
        .collect();
    let expected: Vec<Vec<u8>> = owned.iter().map(|member| member.key().to_vec()).collect();
    assert_eq!(order, expected, "{case_id}: canonical member order");
    assert_eq!(controller.commitment_id_bytes(), Ok(id), "{case_id}");
    let account = controller
        .account_id()
        .expect("a vector controller has live keys");
    assert_eq!(*account.id_bytes(), id, "{case_id}");
    assert_eq!(account, AccountId::new_multisig(policy.clone()));
    assert_eq!(account.bind_signer_policy(Some(policy)), Ok(Some(policy)));
    assert_eq!(account.class(), AccountClass::Multisig);
    assert_eq!(account.curve_id(), None);
    assert_eq!(
        account.single_key_algorithm(),
        Err(AccountAlgorithmError::NotSingleKey)
    );
    assert!(account.is_bound_to(&controller));
    assert!(witness.binds(&account), "{case_id}");
}

fn protocol_vector(entry: &Value, preimage: &[u8]) {
    // The test domain is constructible only inside the crate (`test_only`), so
    // the framing is rebuilt here from the fixture; the inline unit test
    // `protocol_vector_v7` builds the ID through `AccountIdBytes::protocol`.
    let protocol = field(entry, "protocol");
    let frame = |bytes: &[u8]| {
        let mut out = (bytes.len() as u64).to_be_bytes().to_vec();
        out.extend_from_slice(bytes);
        out
    };
    let fields = list(protocol, "fields_hex");
    let mut expected = vec![AccountClass::Protocol.header()];
    expected.extend(frame(&hex_bytes(protocol, "domain_hex")));
    expected.extend_from_slice(&(fields.len() as u64).to_be_bytes());
    for value in fields {
        expected.extend(frame(&hex::decode(value.as_str().unwrap()).unwrap()));
    }
    assert_eq!(expected, preimage);
}

#[test]
fn negative_vectors() {
    let root = vectors();
    for entry in list(&root, "negative") {
        let case_id = text(entry, "case_id");
        match text(entry, "layer") {
            "id_bytes" => {
                let result = AccountIdBytes::parse(&hex_bytes(entry, "input_hex"));
                match text(entry, "outcome") {
                    "error" => assert_eq!(
                        result.map_err(AccountIdBytesError::code),
                        Err(text(entry, "expected_error")),
                        "{case_id}"
                    ),
                    "parses" => {
                        let id = result.unwrap_or_else(|error| panic!("{case_id}: {error}"));
                        let parsed = field(entry, "parsed");
                        assert_eq!(id.class(), class(text(parsed, "class")), "{case_id}");
                        assert_eq!(
                            id.curve_id().map(u64::from),
                            Some(number(parsed, "curve_id")),
                            "{case_id}"
                        );
                    }
                    other => panic!("{case_id}: unknown outcome {other}"),
                }
            }
            "i105" => {
                let discriminant = u16::try_from(number(entry, "chain_discriminant")).unwrap();
                let error =
                    AccountIdBytes::from_i105_for_discriminant(text(entry, "input"), discriminant)
                        .expect_err(case_id);
                assert_eq!(error.code(), text(entry, "expected_error"), "{case_id}");
            }
            "hex" => {
                let error =
                    AccountIdBytes::from_canonical_hex(text(entry, "input")).expect_err(case_id);
                assert_eq!(error.code(), text(entry, "expected_error"), "{case_id}");
            }
            "admission" => {}
            other => panic!("{case_id}: unknown layer {other}"),
        }
    }
}

/// The ID an admission vector's `authority` names: a positive case, or a
/// negative case's own input.
fn authority_id(root: &Value, name: &str) -> AccountIdBytes {
    if name.starts_with('V') {
        id_of(case(root, "positive", name))
    } else {
        AccountIdBytes::parse(&hex_bytes(case(root, "negative", name), "input_hex")).unwrap()
    }
}

fn admission_witness(root: &Value, witness: &Value) -> AuthorityWitness {
    if let Some(source) = witness.get("key_from").and_then(Value::as_str) {
        return witness_of(case(root, "positive", source));
    }
    if let Some(source) = witness.get("members_from").and_then(Value::as_str) {
        let AuthorityWitness::Multisig(policy) = witness_of(case(root, "positive", source)) else {
            panic!("{source} is a multisig vector");
        };
        let Some(order) = witness.get("member_order").and_then(Value::as_array) else {
            return AuthorityWitness::Multisig(policy);
        };
        let members = order
            .iter()
            .map(|name| {
                let name = name.as_str().unwrap();
                policy
                    .members()
                    .iter()
                    .find(|member| member.algorithm().as_static_str() == name)
                    .unwrap()
                    .clone()
            })
            .collect();
        return AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
            policy.version(),
            policy.threshold(),
            members,
        ));
    }
    AuthorityWitness::single(algorithm(witness), hex_bytes(witness, "public_key_hex"))
}

/// An admission vector's transaction: its authority, its witness and the
/// multisig bundle it names (one entry naming member 0), with a primary
/// signature by an unrelated key.
///
/// Every builder refuses a witness that does not bind and a bundle of the
/// wrong shape, so the transaction is made the way a forged one arrives: in
/// its JSON form, whose authority and witness are replaced. `Err` when the
/// JSON decoder already refuses the witness.
fn admission_transaction(
    authority: AccountIdBytes,
    witness: &AuthorityWitness,
    bundle: &str,
) -> Result<SignedTransaction, norito::json::Error> {
    let unrelated = KeyPair::try_random().expect("random key");
    let mut transaction = TransactionBuilder::new(
        test_network(),
        AccountId::new(unrelated.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .sign(unrelated.private_key());
    match bundle {
        "absent" => {}
        "one_entry" | "present" => {
            let entry = MultisigSignature::new(
                0,
                SignatureOf::from_signature(transaction.signature().payload().clone()),
            );
            transaction.set_multisig_signatures(MultisigSignatures::new(vec![entry]));
        }
        other => panic!("unknown multisig_signatures {other}"),
    }
    let mut value = norito::json::to_value(&transaction).expect("transaction JSON");
    let object = value.as_object_mut().expect("transaction JSON object");
    object.insert(
        "authority_witness".to_owned(),
        norito::json::to_value(witness).expect("witness JSON"),
    );
    object
        .get_mut("payload")
        .and_then(Value::as_object_mut)
        .expect("payload JSON object")
        .insert(
            "authority".to_owned(),
            norito::json::to_value(&AccountId::from_id_bytes(authority)).expect("ID JSON"),
        );
    norito::json::from_value(value)
}

/// The binding steps of section 5.3, each twice: W1 (class), W2 (witness
/// class), W3 (witness shape, here its commitment) and W4 (binding) on the
/// values alone, and every step, W2b (the bundle shape) included, on a
/// transaction whose verifier names the vector's error. The primary
/// signature is by an unrelated key: every step precedes signature checks.
///
/// TODO(account-id cutover): the N18 `paths` other than the ordinary one
/// (`single_ed25519_fast_path`, `batch_ed25519_precheck`) are `iroha_core`
/// admission paths; that package asserts them, and steps A and S, from these
/// vectors.
#[test]
fn admission_vectors_refuse_their_witness_binding() {
    let root = vectors();
    for entry in list(&root, "negative") {
        let Some(admission) = (match text(entry, "layer") {
            "admission" => Some(entry),
            _ => entry.get("admission"),
        }) else {
            continue;
        };
        let case_id = text(admission, "case_id");
        let authority = authority_id(&root, text(admission, "authority"));
        let witness = admission_witness(&root, field(admission, "witness"));
        match text(admission, "expected_step") {
            "W1" => assert_eq!(authority.class(), AccountClass::Protocol, "{case_id}"),
            "W2" => assert_ne!(witness.class(), authority.class(), "{case_id}"),
            "W3" => {
                assert_eq!(
                    witness.commitment_id_bytes(),
                    Err(CommitmentInputError::NonCanonicalMemberOrder),
                    "{case_id}"
                );
                let forbidden = hex_bytes(admission, "forbidden_id_hex");
                for positive in list(&root, "positive") {
                    assert_ne!(hex_bytes(positive, "id_hex"), forbidden, "{case_id}");
                }
            }
            "W4" => {
                assert_eq!(witness.class(), authority.class(), "{case_id}");
                assert_ne!(witness.commitment_id_bytes(), Ok(authority), "{case_id}");
            }
            "W2b" => {}
            other => panic!("{case_id}: unknown step {other}"),
        }
        match admission_transaction(authority, &witness, text(admission, "multisig_signatures")) {
            Ok(transaction) => {
                let error = transaction.verify_signature().expect_err(case_id);
                let name = format!("{error:?}");
                assert_eq!(
                    name.split('(').next(),
                    Some(text(admission, "expected_error")),
                    "{case_id}: {name}"
                );
            }
            Err(error) => assert_eq!(
                text(admission, "expected_step"),
                "W3",
                "{case_id}: only a malformed witness may fail to decode: {error}"
            ),
        }
    }
}

/// Length and BLAKE2b-256 of the bare Norito payload (default compact layout)
/// of every witness the vectors carry: each positive vector's controller and
/// each admission vector's witness. Computed outside the Rust codec, from the
/// fixture and the `norito.md` record rules that `witness_record` below also
/// follows. TODO(account-id cutover): the regenerated fixture
/// carries these frames itself (section 11 item 10).
const WITNESS_PAYLOAD_PINS: [(&str, usize, &str); 17] = [
    (
        "V1",
        50,
        "269c58cc4e09aa72e59af73af8e2430bfc74fbcd2b533c10b688fd389ec3fe3f",
    ),
    (
        "V2",
        51,
        "6a74e485e9ac3500415b53ba0ad744cbe53e57884e088118e0356e741c8d9111",
    ),
    (
        "V3",
        1971,
        "787128739e07c9d790d435e580e4eb11054cc8cfc1bba22c25727e5f2f63e764",
    ),
    (
        "V4",
        2611,
        "f75d0d6d490bca0c5158ae414570535bd219727f44175d09a7e499af1705fc00",
    ),
    (
        "V5",
        171,
        "6abaac248e0ec03fbe138c2748b691aab8deb1c62138fff219b5abe25ec72803",
    ),
    (
        "V6",
        5937,
        "8f037c77dae40664f63662c0ec04603e22df4007baa015a4b209da11b7c4559d",
    ),
    (
        "V8",
        5987,
        "b357012e938f1c9081c91a424877454c7e22ef055cc57d5f786fe49c517f3c46",
    ),
    (
        "V9",
        274,
        "28443e8aa81747133cf14228da4867bb07dee969b548620528abb090292009de",
    ),
    (
        "V10",
        275,
        "28ba536d75f0d5056857979d3711b29df4187654b1c4a969e429e37027108305",
    ),
    (
        "N13",
        1971,
        "787128739e07c9d790d435e580e4eb11054cc8cfc1bba22c25727e5f2f63e764",
    ),
    (
        "N14",
        51,
        "6a74e485e9ac3500415b53ba0ad744cbe53e57884e088118e0356e741c8d9111",
    ),
    (
        "N15",
        5987,
        "214b38c2eff74f1fdff1adfa1db1caa6901f3cbd790afe9f5df92c093fd1266d",
    ),
    (
        "N16",
        50,
        "269c58cc4e09aa72e59af73af8e2430bfc74fbcd2b533c10b688fd389ec3fe3f",
    ),
    (
        "N17",
        171,
        "6abaac248e0ec03fbe138c2748b691aab8deb1c62138fff219b5abe25ec72803",
    ),
    (
        "N18",
        50,
        "269c58cc4e09aa72e59af73af8e2430bfc74fbcd2b533c10b688fd389ec3fe3f",
    ),
    (
        "N19",
        171,
        "6abaac248e0ec03fbe138c2748b691aab8deb1c62138fff219b5abe25ec72803",
    ),
    (
        "N20",
        50,
        "068bea6759eafd76f2ad86d1ff6a1c49286515f919f6b199717f353bc3b41459",
    ),
];

/// The section 5.2 record from the `norito.md` rules: an enum variant is its
/// little-endian `u32` tag and its fields, every field is a compact length and
/// its payload, a sequence count is a little-endian `u64`, `Vec<u8>` is its
/// count and the raw bytes, and an `Algorithm` (a derived fieldless enum) is its
/// wire tag, the fixture's `public_key_wire_tag`, as a little-endian `u32`.
fn witness_record(witness: &AuthorityWitness) -> Vec<u8> {
    fn varint(mut value: usize, out: &mut Vec<u8>) {
        while value >= 0x80 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }
    fn field(payload: &[u8], out: &mut Vec<u8>) {
        varint(payload.len(), out);
        out.extend_from_slice(payload);
    }
    fn key_field(key: &[u8], out: &mut Vec<u8>) {
        let mut bytes = (key.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(key);
        field(&bytes, out);
    }
    let mut out = Vec::new();
    match witness {
        AuthorityWitness::Single { algorithm, key } => {
            out.extend_from_slice(&0_u32.to_le_bytes());
            field(&(*algorithm as u32).to_le_bytes(), &mut out);
            key_field(key, &mut out);
        }
        AuthorityWitness::Multisig(policy) => {
            let mut sequence = (policy.members().len() as u64).to_le_bytes().to_vec();
            for member in policy.members() {
                let mut entry = Vec::new();
                field(&(member.algorithm() as u32).to_le_bytes(), &mut entry);
                key_field(member.key(), &mut entry);
                field(&member.weight().to_le_bytes(), &mut entry);
                field(&entry, &mut sequence);
            }
            let mut record = Vec::new();
            field(&[policy.version()], &mut record);
            field(&policy.threshold().to_le_bytes(), &mut record);
            field(&sequence, &mut record);
            out.extend_from_slice(&1_u32.to_le_bytes());
            field(&record, &mut out);
        }
    }
    out
}

/// Every witness the vectors carry, with the step W3 verdict its vector
/// implies: only N15 (members in wire-tag order) is malformed.
fn vector_witnesses(root: &Value) -> Vec<(String, AuthorityWitness, bool)> {
    let mut witnesses = Vec::new();
    for entry in list(root, "positive") {
        if entry.get("controller").is_some() {
            witnesses.push((text(entry, "case_id").to_owned(), witness_of(entry), true));
        }
    }
    for entry in list(root, "negative") {
        let Some(admission) = (match text(entry, "layer") {
            "admission" => Some(entry),
            _ => entry.get("admission"),
        }) else {
            continue;
        };
        witnesses.push((
            text(admission, "case_id").to_owned(),
            admission_witness(root, field(admission, "witness")),
            text(admission, "expected_step") != "W3",
        ));
    }
    witnesses
}

#[test]
fn vector_witnesses_have_their_section_5_2_frames() {
    use iroha_crypto::blake2::{
        Blake2b,
        digest::{Digest, consts::U32},
    };

    let root = vectors();
    let witnesses = vector_witnesses(&root);
    assert_eq!(witnesses.len(), WITNESS_PAYLOAD_PINS.len());
    for ((case_id, witness, well_formed), (pinned_case, pinned_len, pinned_digest)) in
        witnesses.iter().zip(WITNESS_PAYLOAD_PINS)
    {
        assert_eq!(case_id, pinned_case);
        let payload = norito::codec::encode_adaptive(witness);
        assert_eq!(payload, witness_record(witness), "{case_id}");
        assert_eq!(payload.len(), pinned_len, "{case_id}");
        assert_eq!(
            hex::encode(Blake2b::<U32>::digest(&payload)),
            pinned_digest,
            "{case_id}"
        );

        // Both decoders give the witness back, decoding no key.
        assert_eq!(
            &norito::codec::decode_adaptive::<AuthorityWitness>(&payload).unwrap(),
            witness,
            "{case_id}"
        );
        let frame = norito::to_bytes(witness).unwrap();
        assert_eq!(
            &norito::core::decode_from_bytes::<AuthorityWitness>(&frame).unwrap(),
            witness,
            "{case_id}"
        );
        let json = norito::json::to_json(witness).unwrap();
        assert_eq!(
            &norito::json::from_str::<AuthorityWitness>(&json).unwrap(),
            witness,
            "{case_id}"
        );

        // Step W3, then a commitment for every witness that passes it.
        if *well_formed {
            assert_eq!(witness.check_structure(), Ok(()), "{case_id}");
            assert!(witness.commitment_id_bytes().is_ok(), "{case_id}");
        } else {
            assert_eq!(
                witness.check_structure(),
                Err(WitnessStructureError::Policy(
                    CommitmentInputError::NonCanonicalMemberOrder
                )),
                "{case_id}"
            );
        }
    }
}

#[test]
fn vector_controllers_have_the_witness_json_form() {
    // A positive vector's witness and its controller have the same JSON.
    // Every key decodes in a default-feature build (`controller_of`).
    let root = vectors();
    for entry in list(&root, "positive") {
        if entry.get("controller").is_none() {
            continue;
        }
        let case_id = text(entry, "case_id");
        assert_eq!(
            norito::json::to_json(&witness_of(entry)).unwrap(),
            norito::json::to_json(&controller_of(entry)).unwrap(),
            "{case_id}"
        );
    }
}

#[test]
fn retired_literals_report_their_normalization_version() {
    let retired = read_fixture("address_vectors.json");
    let positives = list(field(&retired, "cases"), "positive");
    assert!(!positives.is_empty());
    for entry in positives {
        let i105 = field(field(entry, "encodings"), "i105");
        let literal = text(i105, "string");
        let prefix = u16::try_from(number(i105, "prefix")).unwrap();
        let error = AccountIdBytes::from_i105_for_discriminant(literal, prefix)
            .expect_err(text(entry, "case_id"));
        assert_eq!(error, AccountIdBytesError::InvalidNormVersion(1));
        assert_eq!(error.code(), "ERR_INVALID_NORM_VERSION");
        let canonical = text(field(entry, "encodings"), "canonical_hex");
        let bytes = hex::decode(canonical.trim_start_matches("0x")).unwrap();
        assert_eq!(
            AccountIdBytes::parse(&bytes),
            Err(AccountIdBytesError::InvalidNormVersion(1))
        );
        // The public types refuse the retired forms with the same cause.
        assert!(matches!(
            AccountAddress::from_canonical_bytes(&bytes),
            Err(AccountAddressError::InvalidNormVersion(1))
        ));
        assert!(matches!(
            AccountAddress::from_i105_for_discriminant(literal, Some(prefix)),
            Err(AccountAddressError::InvalidNormVersion(1))
        ));
        assert!(AccountId::parse_encoded(literal).is_err());
        let payload = norito::codec::Encode::encode(&bytes);
        assert!(norito::codec::decode_exact_from_slice::<AccountId>(&payload).is_err());
    }
}

/// Today's public text entry points report a numeric sentinel with a leading
/// zero as an unsupported address format, which `AccountId::parse_encoded`
/// gives as an invalid account literal. The commitment decoder reports it as a
/// missing sentinel; the public entry points must keep today's results when
/// they move to that decoder at the cutover.
#[test]
fn numeric_sentinel_with_a_leading_zero_keeps_its_public_result() {
    let retired = read_fixture("address_vectors.json");
    let literal = text(
        field(
            field(&list(field(&retired, "cases"), "positive")[0], "encodings"),
            "i105",
        ),
        "string",
    );
    let respelled = literal.replacen("sora", "n0753", 1);
    assert!(matches!(
        AccountAddress::parse_encoded(&respelled, None),
        Err(AccountAddressError::UnsupportedAddressFormat)
    ));
    assert!(matches!(
        AccountId::parse_encoded(&respelled),
        Err(AccountIdParseError::InvalidFormat)
    ));

    let root = vectors();
    let v1 = text(field(case(&root, "positive", "V1"), "i105"), "sora");
    assert_eq!(
        AccountIdBytes::from_i105(&v1.replacen("sora", "n0753", 1)),
        Err(AccountIdBytesError::MissingI105Sentinel)
    );
}

/// The protocol accounts of this crate are protocol-class commitments of their
/// registered domains and fields (section 3); the non-signing Ed25519
/// derivation is retired.
#[test]
fn protocol_accounts_are_protocol_commitments() {
    let asset = sccp_taira_xor_asset_definition_id();
    let aid_bytes = asset.aid_bytes();
    assert_eq!(
        protocol_domains::BOND_VAULT.as_bytes(),
        b"iroha:bond:vault:v1"
    );
    let vault = bond_vault_account_id(&asset);
    assert_eq!(
        vault,
        AccountId::protocol(protocol_domains::BOND_VAULT, &[aid_bytes.as_slice()])
    );
    assert_eq!(vault.class(), AccountClass::Protocol);

    let network = test_network();
    assert_eq!(
        protocol_domains::SCCP_ROUTE_ESCROW.as_bytes(),
        b"iroha:sccp:v1:route-escrow"
    );
    let escrow = sccp_route_escrow_account_id_v1(&network, "taira_eth_xor", "xor");
    assert_eq!(
        escrow,
        AccountId::protocol(
            protocol_domains::SCCP_ROUTE_ESCROW,
            &[network.as_bytes(), b"taira_eth_xor", b"xor"],
        )
    );
    assert_eq!(escrow.class(), AccountClass::Protocol);
    assert_ne!(vault, escrow);
}
