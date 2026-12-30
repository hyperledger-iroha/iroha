//! Cross-SDK account commitments, policy openings and malformed ID frames.

use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::account::{
    AccountId, MultisigMember, MultisigPolicy, address::ChainDiscriminantGuard, curve::CurveId,
};
use norito::{codec::Encode, json::Value};

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}
fn text(value: impl Into<String>) -> Value {
    Value::String(value.into())
}
fn key(algorithm: Algorithm, index: u32) -> PublicKey {
    let mut seed = vec![0xA5; 32];
    seed[..4].copy_from_slice(&index.to_le_bytes());
    KeyPair::try_from_seed(seed, algorithm)
        .expect("public deterministic fixture key")
        .into_parts()
        .0
}
fn member(key: PublicKey, weight: u16) -> MultisigMember {
    MultisigMember::new(key, weight).unwrap()
}
fn single_case(public_key: &PublicKey) -> Value {
    let (algorithm, payload) = public_key.try_to_bytes().unwrap();
    let account = AccountId::new(public_key.clone());
    assert_eq!(account.bind_signer_key(public_key), Ok(public_key));
    let mut vector = account_case(algorithm.as_static_str(), &account, None);
    // The commitment deliberately does not reveal the key. Supply its opening separately.
    vector
        .as_object_mut()
        .unwrap()
        .insert("public_key_hex".to_owned(), text(hex::encode(payload)));
    vector
}
fn multisig_case(name: &str, policy: &MultisigPolicy) -> Value {
    account_case(name, &AccountId::new_multisig(policy.clone()), Some(policy))
}
/// One positive vector. `policy` is the multisig policy the account was built
/// from (`None` for a single key); it must bind the account, since an account ID
/// does not yield its policy (`specs/account_id_commitment.md` section 6.2).
fn account_case(name: &str, account: &AccountId, policy: Option<&MultisigPolicy>) -> Value {
    assert_eq!(
        account.bind_signer_policy(policy),
        Ok(policy),
        "{name}: the fixture policy binds the account"
    );
    assert_eq!(
        account.encode(),
        account.id_bytes().as_bytes().to_vec().encode()
    );
    let canonical = norito::encode_canonical(account).unwrap();
    assert_eq!(
        norito::decode_canonical::<AccountId>(&canonical).unwrap(),
        *account
    );
    let literal = account.canonical_i105().unwrap();
    assert_eq!(AccountId::parse_encoded(&literal).unwrap(), *account);
    let (raw, flags) = norito::codec::encode_with_header_flags(account);
    assert_eq!(
        norito::core::frame_bare_with_header_flags::<AccountId>(&raw, flags).unwrap(),
        canonical,
        "{name}: payload and layout flags must reproduce the canonical frame"
    );
    let policy = policy.map_or(Value::Null, |policy| {
        object([
            ("version", u64::from(policy.version()).into()),
            ("threshold", u64::from(policy.threshold()).into()),
            (
                "members",
                Value::Array(
                    policy
                        .members()
                        .iter()
                        .map(|member| {
                            let (algorithm, payload) = member.public_key().try_to_bytes().unwrap();
                            object([
                                ("algorithm", text(algorithm.as_static_str())),
                                (
                                    "curve_id",
                                    u64::from(CurveId::from_algorithm(algorithm).as_u8()).into(),
                                ),
                                ("public_key_hex", text(hex::encode(payload))),
                                ("weight", u64::from(member.weight()).into()),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    });
    object([
        ("name", text(name)),
        ("i105", text(literal)),
        (
            "canonical_address_hex",
            text(account.to_canonical_hex().unwrap().trim_start_matches("0x")),
        ),
        ("account_id_payload_hex", text(hex::encode(raw))),
        ("account_id_frame_hex", text(hex::encode(canonical))),
        ("layout_flags", u64::from(flags).into()),
        ("policy", policy),
    ])
}

/// Encode deliberately invalid ID bytes in a valid Norito frame.
/// Each case must reach the ID parser before failing.
fn malformed_ids(account: &AccountId) -> Vec<Value> {
    let bytes = account.id_bytes().as_bytes();
    let mut cases = Vec::new();
    for (name, index, value) in [
        ("reserved-bit", 0, 0x05),
        ("unknown-class", 0, 0x1c),
        ("unknown-version", 0, 0x24),
        ("wrong-normalization", 0, 0x06),
        ("single-without-curve", 1, 0),
        ("multisig-with-curve", 0, 0x0c),
        ("protocol-with-curve", 0, 0x14),
    ] {
        let mut id = bytes.to_vec();
        id[index] = value;
        let (raw, flags) = norito::codec::encode_with_header_flags(&id);
        let framed = norito::core::frame_bare_with_header_flags::<AccountId>(&raw, flags).unwrap();
        assert!(
            norito::decode_canonical::<AccountId>(&framed).is_err(),
            "{name}"
        );
        cases.push(object([
            ("name", text(name)),
            ("account_id_payload_hex", text(hex::encode(raw))),
            ("account_id_frame_hex", text(hex::encode(framed))),
            ("layout_flags", u64::from(flags).into()),
        ]));
    }
    cases
}

/// Emit checked commitments and malformed ID frames as Norito JSON.
pub fn emit() {
    let _chain = ChainDiscriminantGuard::enter(753);
    let _layout = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let algorithms = [
        Algorithm::Ed25519,
        Algorithm::Secp256k1,
        Algorithm::BlsNormal,
        Algorithm::BlsSmall,
        Algorithm::MlDsa,
        Algorithm::Gost3410_2012_256ParamSetA,
        Algorithm::Gost3410_2012_256ParamSetB,
        Algorithm::Gost3410_2012_256ParamSetC,
        Algorithm::Gost3410_2012_512ParamSetA,
        Algorithm::Gost3410_2012_512ParamSetB,
        Algorithm::Sm2,
    ];
    let keys: Vec<_> = algorithms
        .into_iter()
        .enumerate()
        .map(|(index, algorithm)| {
            key(
                algorithm,
                u32::try_from(index).expect("fixture algorithm index fits u32"),
            )
        })
        .collect();
    let mut positives = Vec::new();
    for public_key in &keys {
        positives.push(single_case(public_key));
    }
    let negatives = malformed_ids(&AccountId::new(keys[0].clone()));
    let base = MultisigPolicy::new(
        2,
        vec![
            member(key(Algorithm::Ed25519, 11), 1),
            member(key(Algorithm::Ed25519, 22), 2),
        ],
    )
    .unwrap();
    positives.push(multisig_case("weighted-two", &base));
    positives.push(multisig_case(
        "threshold-three",
        &MultisigPolicy::new(3, base.members().to_vec()).unwrap(),
    ));
    positives.push(multisig_case(
        "weights-swapped",
        &MultisigPolicy::new(
            2,
            base.members()
                .iter()
                .map(|m| member(m.public_key().clone(), 3 - m.weight()))
                .collect(),
        )
        .unwrap(),
    ));
    positives.push(multisig_case(
        "all-eleven-algorithms",
        &MultisigPolicy::new(
            11,
            keys.into_iter()
                .enumerate()
                .map(|(index, key)| {
                    member(
                        key,
                        u16::try_from(index + 1).expect("fixture member weight fits u16"),
                    )
                })
                .collect(),
        )
        .unwrap(),
    ));
    positives.push(multisig_case(
        "members-256",
        &MultisigPolicy::new(
            256,
            (0..256)
                .map(|index| member(key(Algorithm::Ed25519, 1000 + index), 1))
                .collect(),
        )
        .unwrap(),
    ));

    let fixture = object([
        ("schema", text("iroha.account.multisig-wire.v1")),
        ("chain_discriminant", 753u64.into()),
        ("positive", Value::Array(positives)),
        ("negative", Value::Array(negatives)),
    ]);
    println!("{}", norito::json::to_json(&fixture).unwrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_vectors_cover_valid_and_malformed_commitments() {
        let public_key = key(Algorithm::Ed25519, 0);
        let account = AccountId::new(public_key.clone());
        let value = single_case(&public_key);
        let expected = hex::encode(public_key.try_to_bytes().unwrap().1);
        assert_eq!(
            value.get("public_key_hex").unwrap().as_str(),
            Some(expected.as_str())
        );
        assert_eq!(
            value
                .get("canonical_address_hex")
                .unwrap()
                .as_str()
                .unwrap()
                .len(),
            100
        );
        assert_eq!(malformed_ids(&account).len(), 7);
    }
}
