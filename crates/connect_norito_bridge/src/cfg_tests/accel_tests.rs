use std::{
    collections::BTreeMap,
    ffi::CString,
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    ptr, slice,
};

use iroha_crypto::KeyPair;
use iroha_data_model::prelude::TransferBox;

use super::*;

const AUTHORITY_FEE_PAYMENT_JSON: &[u8] =
    br#"{"payer":"authority","value":{"charge_limits":[],"gas_limit":null}}"#;

fn fixture_key_pair(seed: u8) -> KeyPair {
    let mut material = [0u8; 32];
    let domain = b"connect-accel-test-seed";
    material[..domain.len()].copy_from_slice(domain);
    material[31] = seed;
    KeyPair::try_from_seed(material.to_vec(), Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair")
}

#[test]
fn fixture_key_pair_uses_checked_seed_derivation() {
    assert_eq!(fixture_key_pair(0).algorithm(), Algorithm::Ed25519);
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

pub(super) fn sample_account(_domain: &str, seed: u8) -> (CString, Vec<u8>) {
    let keypair = fixture_key_pair(seed);
    let (public_key, private_key) = keypair.into_parts();
    let account_id = AccountId::new(public_key);
    let account = CString::new(account_id.to_string()).expect("valid cstring");
    let (_, bytes) = private_key.to_bytes();
    (account, bytes)
}

pub(super) fn sample_destination(_domain: &str, seed: u8) -> CString {
    let keypair = fixture_key_pair(seed);
    let (public_key, _) = keypair.into_parts();
    let account_id = AccountId::new(public_key);
    CString::new(account_id.to_string()).expect("valid cstring")
}

pub(super) fn cstring(s: &str) -> CString {
    CString::new(s).expect("valid cstring")
}

fn proof_bytes_hash_hex(bytes: &[u8]) -> String {
    let hash: [u8; Hash::LENGTH] = Hash::new(bytes).into();
    hex::encode(hash)
}

fn proof_attachment_json(backend: &str, proof_b64: &str, envelope_hash_hex: &str) -> String {
    format!(
        r#"{{"backend":"{backend}","proof_b64":"{proof_b64}","vk_ref":{{"backend":"{backend}","name":"vk1"}},"envelope_hash_hex":"{envelope_hash_hex}"}}"#
    )
}

fn parse_proof_attachment_test_json(json: &str) -> BridgeResult<ProofAttachment> {
    parse_proof_attachment_from_json_slice(json.as_bytes())
}

fn assert_proof_attachment_json_rejected(label: &str, json: &str) {
    assert!(
        matches!(
            parse_proof_attachment_test_json(json),
            Err(BridgeError::ProofAttachment)
        ),
        "{label}"
    );
}

fn proof_attachment_json_with_lane(lane: &str) -> String {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let mut json = proof_attachment_json("halo2/ipa", "AA==", &envelope_hash_hex);
    json.insert_str(json.len() - 1, &format!(r#", "lane_privacy":{lane}"#));
    json
}

fn json_byte_array(bytes: &[u8]) -> String {
    format!(
        "[{}]",
        bytes
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn lane_privacy_json(leaf_index: u64, audit_path: &[Option<Vec<u8>>]) -> String {
    let leaf = json_byte_array(&[0xAA; 32]);
    let path = audit_path
        .iter()
        .map(|sibling| {
            sibling
                .as_deref()
                .map_or_else(|| "null".to_owned(), json_byte_array)
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"commitment_id":7,"witness":{{"kind":"merkle","payload":{{"leaf":{leaf},"proof":{{"leaf_index":{leaf_index},"audit_path":[{path}]}}}}}}}}"#
    )
}

fn chain_guard() -> std::sync::MutexGuard<'static, ()> {
    super::test_support::chain_discriminant_guard()
}

fn decode_signed(ptr: *mut u8, len: c_ulong) -> SignedTransaction {
    let bytes = unsafe { slice::from_raw_parts(ptr, len as usize) };
    decode_signed_transaction(bytes).expect("decode signed transaction")
}

fn asset_definition_literal(domain: &str, name: &str) -> String {
    AssetDefinitionId::new(
        DomainId::try_new(domain, "universal").expect("domain"),
        Name::from_str(name).expect("name"),
    )
    .to_string()
}

fn asset_definition_cstring(domain: &str, name: &str) -> CString {
    cstring(&asset_definition_literal(domain, name))
}

fn call_shield_encoder(
    ephemeral: &[u8; 32],
    ciphertext: &[u8],
    algorithm: Option<Algorithm>,
) -> (c_int, *mut u8, c_ulong, [u8; 32]) {
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("bank", 1);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let amount = cstring("7");
    let note_commitment = [0x33_u8; 32];
    let nonce = [0x44_u8; 24];
    let mut out_signed_ptr: *mut u8 = ptr::null_mut();
    let mut out_signed_len: c_ulong = 0;
    let mut out_hash = [0_u8; 32];
    let result = unsafe {
        if let Some(algorithm) = algorithm {
            connect_norito_encode_shield_signed_transaction_alg(
                chain.as_ptr(),
                chain.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                1,
                0,
                0,
                asset_definition.as_ptr(),
                asset_definition.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                amount.as_ptr(),
                amount.as_bytes().len() as c_ulong,
                note_commitment.as_ptr(),
                note_commitment.len() as c_ulong,
                ephemeral.as_ptr(),
                ephemeral.len() as c_ulong,
                nonce.as_ptr(),
                nonce.len() as c_ulong,
                ciphertext.as_ptr(),
                ciphertext.len() as c_ulong,
                AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
                AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
                private.as_ptr(),
                private.len() as c_ulong,
                algorithm as u8,
                &mut out_signed_ptr,
                &mut out_signed_len,
                out_hash.as_mut_ptr(),
                out_hash.len() as c_ulong,
            )
        } else {
            connect_norito_encode_shield_signed_transaction(
                chain.as_ptr(),
                chain.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                1,
                0,
                0,
                asset_definition.as_ptr(),
                asset_definition.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                amount.as_ptr(),
                amount.as_bytes().len() as c_ulong,
                note_commitment.as_ptr(),
                note_commitment.len() as c_ulong,
                ephemeral.as_ptr(),
                ephemeral.len() as c_ulong,
                nonce.as_ptr(),
                nonce.len() as c_ulong,
                ciphertext.as_ptr(),
                ciphertext.len() as c_ulong,
                AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
                AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
                private.as_ptr(),
                private.len() as c_ulong,
                &mut out_signed_ptr,
                &mut out_signed_len,
                out_hash.as_mut_ptr(),
                out_hash.len() as c_ulong,
            )
        }
    };
    (result, out_signed_ptr, out_signed_len, out_hash)
}

fn call_plain_ballot_encoder(
    amount: &str,
    algorithm: Option<Algorithm>,
) -> (c_int, *mut u8, c_ulong, [u8; 32]) {
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("governance", 30);
    let owner = sample_destination("governance", 31);
    let referendum_id = cstring("ref-plain");
    let amount = cstring(amount);
    let mut out_signed_ptr: *mut u8 = ptr::null_mut();
    let mut out_signed_len: c_ulong = 0;
    let mut out_hash = [0_u8; 32];
    let result = unsafe {
        if let Some(algorithm) = algorithm {
            connect_norito_encode_governance_cast_plain_ballot_signed_transaction_alg(
                chain.as_ptr(),
                chain.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                1,
                0,
                0,
                referendum_id.as_ptr(),
                referendum_id.as_bytes().len() as c_ulong,
                owner.as_ptr(),
                owner.as_bytes().len() as c_ulong,
                amount.as_ptr(),
                amount.as_bytes().len() as c_ulong,
                42,
                1,
                AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
                AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
                private.as_ptr(),
                private.len() as c_ulong,
                algorithm as u8,
                &mut out_signed_ptr,
                &mut out_signed_len,
                out_hash.as_mut_ptr(),
                out_hash.len() as c_ulong,
            )
        } else {
            connect_norito_encode_governance_cast_plain_ballot_signed_transaction(
                chain.as_ptr(),
                chain.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                1,
                0,
                0,
                referendum_id.as_ptr(),
                referendum_id.as_bytes().len() as c_ulong,
                owner.as_ptr(),
                owner.as_bytes().len() as c_ulong,
                amount.as_ptr(),
                amount.as_bytes().len() as c_ulong,
                42,
                1,
                AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
                AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
                private.as_ptr(),
                private.len() as c_ulong,
                &mut out_signed_ptr,
                &mut out_signed_len,
                out_hash.as_mut_ptr(),
                out_hash.len() as c_ulong,
            )
        }
    };
    (result, out_signed_ptr, out_signed_len, out_hash)
}

#[test]
fn governance_plain_ballot_encoders_preserve_canonical_quantity_amounts() {
    let _guard = chain_guard();
    let wide = "340282366920938463463374607431768211456.25";
    for algorithm in [None, Some(Algorithm::Ed25519)] {
        for amount in ["1.25", wide] {
            let (result, out_signed_ptr, out_signed_len, out_hash) =
                call_plain_ballot_encoder(amount, algorithm);
            assert_eq!(result, 0, "canonical Quantity {amount:?} must encode");
            assert!(!out_signed_ptr.is_null());
            assert_signed_hash_matches(out_hash, out_signed_ptr, out_signed_len);
            let signed = decode_signed(out_signed_ptr, out_signed_len);
            let ballot = match signed.instructions() {
                Executable::Instructions(instructions) => instructions
                    .first()
                    .and_then(|instruction| instruction.as_any().downcast_ref::<CastPlainBallot>())
                    .expect("plain ballot instruction"),
                other => panic!("unexpected executable: {other:?}"),
            };
            assert_eq!(ballot.amount.to_string(), amount);
            unsafe {
                free(out_signed_ptr.cast());
            }
        }
    }
}

#[test]
fn governance_plain_ballot_encoders_reject_noncanonical_quantities() {
    let _guard = chain_guard();
    for algorithm in [None, Some(Algorithm::Ed25519)] {
        for amount in ["", "-1", "01", "1.0", "+1", " 1", "1 ", "1e3"] {
            let (result, out_signed_ptr, out_signed_len, out_hash) =
                call_plain_ballot_encoder(amount, algorithm);
            assert_eq!(
                result, ERR_QUANTITY_PARSE,
                "invalid public Quantity {amount:?} must be rejected"
            );
            assert!(out_signed_ptr.is_null());
            assert_eq!(out_signed_len, 0);
            assert_eq!(out_hash, [0_u8; 32]);
        }
    }
}

fn call_confidential_payload_encoder(
    ephemeral: &[u8; 32],
    ciphertext: &[u8],
) -> (c_int, *mut u8, c_ulong) {
    let nonce = [0x44_u8; 24];
    let mut out_ptr: *mut u8 = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let result = unsafe {
        connect_norito_encode_confidential_encrypted_payload(
            ephemeral.as_ptr(),
            ephemeral.len() as c_ulong,
            nonce.as_ptr(),
            nonce.len() as c_ulong,
            ciphertext.as_ptr(),
            ciphertext.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    (result, out_ptr, out_len)
}

#[test]
fn decode_asset_id_json_returns_canonical_fields() {
    let _guard = chain_guard();
    let (account_cstr, _) = sample_account("bank", 0);
    let account_literal = account_cstr.to_str().expect("account literal");
    let account_id = AccountId::parse_encoded(account_literal)
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .expect("parse account");
    let definition = AssetDefinitionId::new(
        DomainId::try_new("bank", "universal").expect("domain"),
        "usd".parse().expect("asset name"),
    );
    let asset = AssetId::new(definition.clone(), account_id.clone());
    let asset_literal = cstring(&asset.canonical_literal());

    let mut out_json_ptr: *mut u8 = ptr::null_mut();
    let mut out_json_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_decode_asset_id_json(
            asset_literal.as_ptr(),
            asset_literal.as_bytes().len() as c_ulong,
            &mut out_json_ptr,
            &mut out_json_len,
        )
    };
    assert_eq!(status, 0, "expected successful decode");
    assert!(
        !out_json_ptr.is_null(),
        "decoder should return JSON payload"
    );

    let body = unsafe { slice::from_raw_parts(out_json_ptr, out_json_len as usize) };
    let parsed: JsonValue = norito::json::from_slice(body).expect("decode bridge payload");
    connect_norito_free(out_json_ptr);

    let object = parsed.as_object().expect("json object");
    assert_eq!(
        object.get("asset_id").and_then(JsonValue::as_str),
        Some(asset.canonical_literal().as_str())
    );
    assert_eq!(
        object
            .get("asset_definition_id")
            .and_then(JsonValue::as_str),
        Some(definition.to_string().as_str())
    );
    assert_eq!(
        object.get("account_id").and_then(JsonValue::as_str),
        Some(account_id.to_string().as_str())
    );
}

#[test]
fn chain_discriminant_scopes_restore_nested_context_and_reject_misordered_exit() {
    let _guard = super::test_support::chain_discriminant_guard();
    let baseline = iroha_data_model::account::address::chain_discriminant();
    let outer = connect_norito_chain_discriminant_scope_enter(369);
    assert_ne!(outer, 0);
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        369
    );

    let inner = connect_norito_chain_discriminant_scope_enter(753);
    assert_ne!(inner, 0);
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        753
    );
    assert_eq!(
        connect_norito_chain_discriminant_scope_exit(outer),
        -1,
        "non-LIFO exit must fail closed"
    );
    assert_eq!(
        connect_norito_chain_discriminant_scope_exit(0),
        -1,
        "zero-token underflow must fail closed"
    );
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        753
    );

    assert_eq!(connect_norito_chain_discriminant_scope_exit(inner), 0);
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        369
    );
    assert_eq!(connect_norito_chain_discriminant_scope_exit(outer), 0);
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        baseline
    );
}

#[test]
fn chain_discriminant_scope_rejects_wrong_thread_without_consuming_guard() {
    let _guard = super::test_support::chain_discriminant_guard();
    let baseline = iroha_data_model::account::address::chain_discriminant();
    let token = connect_norito_chain_discriminant_scope_enter(369);
    assert_ne!(token, 0);
    assert_eq!(
        std::thread::spawn(move || connect_norito_chain_discriminant_scope_exit(token))
            .join()
            .expect("wrong-thread exit worker"),
        -1
    );
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        369
    );
    assert_eq!(connect_norito_chain_discriminant_scope_exit(token), 0);
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        baseline
    );
}

#[test]
fn chain_discriminant_scopes_isolate_concurrent_taira_and_sora_account_parsing() {
    let _guard = super::test_support::chain_discriminant_guard();
    let key_pair = KeyPair::try_from_seed(vec![0x71; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let account_id = AccountId::new(key_pair.public_key().clone());
    let address = AccountAddress::from_account_id(&account_id).expect("account address");
    let taira = address
        .to_i105_for_discriminant(369)
        .expect("Taira account");
    let sora = address.to_i105_for_discriminant(753).expect("Sora account");
    let barrier = Arc::new(std::sync::Barrier::new(2));

    let workers = [(369, taira), (753, sora)].map(|(discriminant, literal)| {
        let barrier = Arc::clone(&barrier);
        let account_id = account_id.clone();
        std::thread::spawn(move || {
            let token = connect_norito_chain_discriminant_scope_enter(discriminant);
            assert_ne!(token, 0);
            barrier.wait();
            for _ in 0..512 {
                assert_eq!(
                    parse_account_id(literal.clone()).expect("scoped account parse"),
                    account_id
                );
                std::thread::yield_now();
            }
            barrier.wait();
            assert_eq!(connect_norito_chain_discriminant_scope_exit(token), 0);
        })
    });

    for worker in workers {
        worker.join().expect("chain-discriminant scope worker");
    }
}

fn bridge_keypair_from_seed(algorithm: Algorithm, seed: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut private_ptr = ptr::null_mut();
    let mut private_len = 0;
    let mut public_ptr = ptr::null_mut();
    let mut public_len = 0;
    let status = unsafe {
        connect_norito_keypair_from_seed(
            algorithm as u8,
            seed.as_ptr(),
            seed.len() as c_ulong,
            &mut private_ptr,
            &mut private_len,
            &mut public_ptr,
            &mut public_len,
        )
    };
    assert_eq!(status, 0, "bridge keypair derivation should succeed");
    assert!(!private_ptr.is_null());
    assert!(!public_ptr.is_null());
    let private = unsafe { slice::from_raw_parts(private_ptr, private_len as usize).to_vec() };
    let public = unsafe { slice::from_raw_parts(public_ptr, public_len as usize).to_vec() };
    unsafe {
        free(private_ptr.cast());
        free(public_ptr.cast());
    }
    (private, public)
}

#[test]
fn keypair_from_seed_roundtrip() {
    let _guard = chain_guard();
    let seed = vec![0xA5; 32];
    let expected = KeyPair::try_from_seed(seed.clone(), Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let (expected_public, expected_private) = expected.into_parts();
    let (_alg, expected_private_bytes) = expected_private.to_bytes();
    let (_alg, expected_public_bytes) = expected_public
        .try_to_bytes()
        .expect("checked public bytes");
    let (private_bytes, public_bytes) = bridge_keypair_from_seed(Algorithm::Ed25519, &seed);
    assert_eq!(private_bytes, expected_private_bytes);
    assert_eq!(public_bytes, expected_public_bytes);
}

#[test]
fn keypair_from_seed_private_output_derives_public_key() {
    let _guard = chain_guard();
    let seed = [0x5C; 32];
    let (private_bytes, public_bytes) = bridge_keypair_from_seed(Algorithm::Ed25519, &seed);
    let private_key =
        parse_private_key_with_algorithm(&private_bytes, Algorithm::Ed25519).expect("private");
    let derived = KeyPair::from_private_key(private_key).expect("derive public key");
    let derived_public = checked_public_key_payload(derived.public_key())
        .expect("checked public bytes")
        .to_vec();
    assert_eq!(derived_public, public_bytes);
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
#[test]
fn java_keypair_from_seed_private_output_derives_public_key() {
    let seed = [0x6D; 32];
    let (private_bytes, public_bytes) =
        java_keypair_from_seed_bytes(Algorithm::Ed25519 as jni::sys::jint, &seed)
            .expect("java keypair from seed");
    let private_key =
        parse_private_key_with_algorithm(private_bytes.as_slice(), Algorithm::Ed25519)
            .expect("private");
    let derived = KeyPair::from_private_key(private_key).expect("derive public key");
    let derived_public = checked_public_key_payload(derived.public_key())
        .expect("checked public bytes")
        .to_vec();
    assert_eq!(derived_public.as_slice(), public_bytes.as_slice());
}

#[test]
fn keypair_from_seed_fixture_vector() {
    let _guard = chain_guard();
    let seed = hex::decode("616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032")
        .expect("valid seed hex");
    let expected_public =
        hex::decode("1f857fe980524a2ee4fe65e5d346f7aaadcb636a640f1d191d1c6e158607ba1e")
            .expect("valid public key hex");
    let (_, public_bytes) = bridge_keypair_from_seed(Algorithm::Ed25519, &seed);
    assert_eq!(public_bytes, expected_public);
}

#[test]
fn keypair_from_seed_mldsa_roundtrip() {
    let _guard = chain_guard();
    let seed = b"bridge-mldsa-seed-vector".to_vec();
    let expected = KeyPair::try_from_seed(seed.clone(), Algorithm::MlDsa)
        .expect("fixture seed must derive a valid ML-DSA keypair");
    let (expected_public, expected_private) = expected.into_parts();
    let (_alg, expected_private_bytes) = expected_private.to_bytes();
    let (_alg, expected_public_bytes) = expected_public
        .try_to_bytes()
        .expect("checked public bytes");
    let (private_bytes, public_bytes) = bridge_keypair_from_seed(Algorithm::MlDsa, &seed);
    assert_eq!(private_bytes, expected_private_bytes);
    assert_eq!(public_bytes, expected_public_bytes);
}

#[test]
fn connect_open_app_metadata_roundtrip() {
    let _guard = chain_guard();
    let sid = [0x11u8; 32];
    let app_pk = [0x22u8; 32];
    let chain = CString::new("chain").expect("valid chain id");
    let app_meta = json_object([
        ("name", JsonValue::from("demo")),
        ("url", JsonValue::from("https://example.test")),
        ("icon_hash", JsonValue::from("deadbeef")),
    ]);
    let app_meta_bytes = norito::json::to_vec(&app_meta).expect("encode app metadata");
    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_encode_control_open_ext(
            sid.as_ptr(),
            0,
            7,
            app_pk.as_ptr(),
            app_pk.len() as c_ulong,
            app_meta_bytes.as_ptr(),
            app_meta_bytes.len() as c_ulong,
            chain.as_ptr(),
            ptr::null::<c_uchar>(),
            0,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(status, 0, "expected open frame encode success");
    assert!(!out_ptr.is_null());

    let mut meta_ptr: *mut c_uchar = ptr::null_mut();
    let mut meta_len: c_ulong = 0;
    let meta_status = unsafe {
        connect_norito_decode_control_open_app_metadata_json(
            out_ptr,
            out_len,
            &mut meta_ptr,
            &mut meta_len,
        )
    };
    assert_eq!(meta_status, 0, "expected app metadata decode success");
    assert!(!meta_ptr.is_null());

    let meta_bytes = unsafe { slice::from_raw_parts(meta_ptr, meta_len as usize) };
    let parsed: JsonValue = norito::json::from_slice(meta_bytes).expect("parse app metadata json");
    let obj = parsed.as_object().expect("app metadata object");
    assert_eq!(obj.get("name").and_then(|v| v.as_str()), Some("demo"));
    assert_eq!(
        obj.get("url").and_then(|v| v.as_str()),
        Some("https://example.test")
    );
    assert_eq!(
        obj.get("icon_hash").and_then(|v| v.as_str()),
        Some("deadbeef")
    );

    unsafe {
        if !meta_ptr.is_null() {
            free(meta_ptr as *mut _);
        }
        if !out_ptr.is_null() {
            free(out_ptr as *mut _);
        }
    }
}

fn fixture_private_key() -> Vec<u8> {
    let seed = hex::decode("616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032")
        .expect("fixture seed hex");
    let keypair = KeyPair::try_from_seed(seed, Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let (_alg, private_bytes) = keypair.private_key().to_bytes();
    private_bytes
}

fn fixture_authority(_domain: &str) -> CString {
    let seed = hex::decode("616e64726f69642d666978747572652d7369676e696e672d6b65792d30313032")
        .expect("fixture seed hex");
    let keypair = KeyPair::try_from_seed(seed, Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair");
    let (public_key, _) = keypair.into_parts();
    let account = AccountId::new(public_key);
    CString::new(account.to_string()).expect("valid cstring")
}

fn assert_signed_hash_matches(out_hash: [u8; 32], signed_ptr: *mut u8, signed_len: c_ulong) {
    let signed_bytes = unsafe { slice::from_raw_parts(signed_ptr, signed_len as usize) };
    let signed = decode_signed_transaction(signed_bytes).expect("decode signed transaction");
    assert_eq!(out_hash, *signed.hash().as_ref());
}

#[test]
fn parse_asset_definition_rejects_noncanonical_textual_literal() {
    let err = parse_asset_definition("usd#bank".to_owned())
        .expect_err("noncanonical textual asset definition should fail");
    assert!(matches!(err, BridgeError::AssetDefinition));
}

#[test]
fn parse_asset_definition_accepts_canonical_base58_literal() {
    let canonical = asset_definition_literal("wonderland", "rose");
    let parsed = parse_asset_definition(canonical.clone())
        .expect("canonical base58 asset definition should parse");
    let expected = AssetDefinitionId::parse_address_literal(&canonical)
        .expect("canonical base58 should parse");
    assert_eq!(parsed, expected);
}

#[test]
fn parse_asset_definition_accepts_dataspace_balance_scope_suffix() {
    let canonical = asset_definition_literal("wonderland", "rose");
    let (parsed, scope) =
        parse_asset_definition_with_balance_scope(format!("{canonical}#dataspace:10"))
            .expect("canonical base58 asset definition with dataspace scope should parse");
    let expected = AssetDefinitionId::parse_address_literal(&canonical)
        .expect("canonical base58 should parse");
    assert_eq!(parsed, expected);
    assert_eq!(scope, AssetBalanceScope::Dataspace(DataSpaceId::new(10)));
}

#[test]
fn encode_transfer_preserves_dataspace_balance_scope_suffix() {
    let _scope = super::test_support::ChainDiscriminantScope::enter(42);
    let chain = cstring("00000042");
    let authority = fixture_authority("wonderland");
    let asset_definition = cstring(&format!(
        "{}#dataspace:10",
        asset_definition_literal("wonderland", "rose")
    ));
    let quantity = cstring("15.7500");
    let destination = authority.clone();
    let private_key = fixture_private_key();
    let (result, out_signed_ptr, out_signed_len, _) = call_asset_transaction_encoder(
        AssetTransactionEncoderEntry::Default(connect_norito_encode_transfer_signed_transaction),
        &chain,
        &authority,
        1_736_000_000_000,
        Some(3_500),
        Some(17),
        &asset_definition,
        &quantity,
        &destination,
        &private_key,
    );
    assert_eq!(result, 0, "expected success");
    let signed = decode_signed(out_signed_ptr, out_signed_len);
    match signed.instructions() {
        Executable::Instructions(instructions) => {
            let transfer = instructions
                .first()
                .and_then(|instruction| instruction.as_any().downcast_ref::<TransferBox>())
                .expect("transfer instruction");
            let TransferBox::Asset(transfer) = transfer else {
                panic!("expected asset transfer");
            };
            assert_eq!(
                transfer.source.scope(),
                &AssetBalanceScope::Dataspace(DataSpaceId::new(10))
            );
        }
        other => panic!("unexpected executable: {other:?}"),
    }
    let mut out_json_ptr: *mut u8 = ptr::null_mut();
    let mut out_json_len: c_ulong = 0;
    let decode_status = unsafe {
        connect_norito_decode_signed_transaction_json(
            out_signed_ptr,
            out_signed_len,
            &mut out_json_ptr,
            &mut out_json_len,
        )
    };
    assert_eq!(decode_status, 0, "expected debug JSON decode");
    let json_body = unsafe { slice::from_raw_parts(out_json_ptr, out_json_len as usize) };
    let parsed: JsonValue = norito::json::from_slice(json_body).expect("decode transfer JSON");
    let bridge_debug = parsed
        .as_object()
        .and_then(|object| object.get("bridge_debug"))
        .and_then(JsonValue::as_object)
        .expect("bridge debug object");
    let transfer_scopes = bridge_debug
        .get("transfer_asset_scopes")
        .and_then(JsonValue::as_array)
        .expect("transfer scope array");
    let scope = transfer_scopes
        .first()
        .and_then(JsonValue::as_object)
        .expect("first transfer scope object");
    assert_eq!(
        scope.get("source_scope").and_then(JsonValue::as_str),
        Some("dataspace")
    );
    assert_eq!(
        scope.get("source_dataspace_id").and_then(JsonValue::as_u64),
        Some(10)
    );
    connect_norito_free(out_json_ptr);
    unsafe {
        free(out_signed_ptr as *mut _);
    }
}

type AssetTransactionEncoder = unsafe extern "C" fn(
    *const c_char,
    c_ulong,
    *const c_char,
    c_ulong,
    u64,
    u64,
    c_uchar,
    u32,
    c_uchar,
    *const c_char,
    c_ulong,
    *const c_char,
    c_ulong,
    *const c_char,
    c_ulong,
    *const c_uchar,
    c_ulong,
    *const c_uchar,
    c_ulong,
    *mut *mut c_uchar,
    *mut c_ulong,
    *mut c_uchar,
    c_ulong,
) -> c_int;

type AssetTransactionEncoderWithAlgorithm = unsafe extern "C" fn(
    *const c_char,
    c_ulong,
    *const c_char,
    c_ulong,
    u64,
    u64,
    c_uchar,
    u32,
    c_uchar,
    *const c_char,
    c_ulong,
    *const c_char,
    c_ulong,
    *const c_char,
    c_ulong,
    *const c_uchar,
    c_ulong,
    *const c_uchar,
    c_ulong,
    u8,
    *mut *mut c_uchar,
    *mut c_ulong,
    *mut c_uchar,
    c_ulong,
) -> c_int;

#[derive(Clone, Copy)]
enum AssetTransactionEncoderEntry {
    Default(AssetTransactionEncoder),
    WithAlgorithm(AssetTransactionEncoderWithAlgorithm),
}

#[allow(clippy::too_many_arguments)]
fn call_asset_transaction_encoder(
    encoder: AssetTransactionEncoderEntry,
    chain: &CString,
    authority: &CString,
    creation_time_ms: u64,
    ttl: Option<u64>,
    nonce: Option<u32>,
    asset_definition: &CString,
    quantity: &CString,
    destination: &CString,
    private_key: &[u8],
) -> (c_int, *mut u8, c_ulong, [u8; 32]) {
    let (ttl_ms, ttl_present) = ttl.map_or((0, 0_u8), |value| (value, 1));
    let (nonce, nonce_present) = nonce.map_or((0, 0_u8), |value| (value, 1));
    let mut out_signed_ptr = ptr::null_mut();
    let mut out_signed_len = 0;
    let mut out_hash = [0_u8; 32];
    let result = unsafe {
        match encoder {
            AssetTransactionEncoderEntry::Default(encoder) => encoder(
                chain.as_ptr(),
                chain.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                creation_time_ms,
                ttl_ms,
                ttl_present,
                nonce,
                nonce_present,
                asset_definition.as_ptr(),
                asset_definition.as_bytes().len() as c_ulong,
                quantity.as_ptr(),
                quantity.as_bytes().len() as c_ulong,
                destination.as_ptr(),
                destination.as_bytes().len() as c_ulong,
                AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
                AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
                private_key.as_ptr(),
                private_key.len() as c_ulong,
                &mut out_signed_ptr,
                &mut out_signed_len,
                out_hash.as_mut_ptr(),
                out_hash.len() as c_ulong,
            ),
            AssetTransactionEncoderEntry::WithAlgorithm(encoder) => encoder(
                chain.as_ptr(),
                chain.as_bytes().len() as c_ulong,
                authority.as_ptr(),
                authority.as_bytes().len() as c_ulong,
                creation_time_ms,
                ttl_ms,
                ttl_present,
                nonce,
                nonce_present,
                asset_definition.as_ptr(),
                asset_definition.as_bytes().len() as c_ulong,
                quantity.as_ptr(),
                quantity.as_bytes().len() as c_ulong,
                destination.as_ptr(),
                destination.as_bytes().len() as c_ulong,
                AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
                AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
                private_key.as_ptr(),
                private_key.len() as c_ulong,
                Algorithm::Ed25519 as u8,
                &mut out_signed_ptr,
                &mut out_signed_len,
                out_hash.as_mut_ptr(),
                out_hash.len() as c_ulong,
            ),
        }
    };
    (result, out_signed_ptr, out_signed_len, out_hash)
}

fn call_default_transfer_encoder(
    chain: &CString,
    authority: &CString,
    asset_definition: &CString,
    quantity: &CString,
    destination: &CString,
    private_key: &[u8],
) -> (c_int, *mut u8, c_ulong, [u8; 32]) {
    call_asset_transaction_encoder(
        AssetTransactionEncoderEntry::Default(connect_norito_encode_transfer_signed_transaction),
        chain,
        authority,
        1,
        None,
        None,
        asset_definition,
        quantity,
        destination,
        private_key,
    )
}

#[test]
fn swift_parity_asset_hashes_match_fixtures() {
    let _scope = super::test_support::ChainDiscriminantScope::enter(42);
    // Each label is the former standalone test name, retained for failure diagnostics.
    for (legacy_test, encoder, chain_literal, creation_time_ms, ttl_ms, nonce, quantity) in [
        (
            "swift_parity_transfer_hash_matches_fixture",
            AssetTransactionEncoderEntry::Default(
                connect_norito_encode_transfer_signed_transaction,
            ),
            "00000042",
            1_736_000_000_000,
            3_500,
            17,
            "15.7500",
        ),
        (
            "swift_parity_mint_hash_matches_fixture",
            AssetTransactionEncoderEntry::Default(connect_norito_encode_mint_signed_transaction),
            "00000043",
            1_736_001_000_000,
            2_000,
            19,
            "42.0100",
        ),
        (
            "swift_parity_burn_hash_matches_fixture",
            AssetTransactionEncoderEntry::Default(connect_norito_encode_burn_signed_transaction),
            "00000044",
            1_736_002_000_000,
            1_800,
            23,
            "5.2500",
        ),
    ] {
        let chain = cstring(chain_literal);
        let authority = fixture_authority("wonderland");
        let asset_definition = asset_definition_cstring("wonderland", "rose");
        let quantity = cstring(quantity);
        let destination = authority.clone();
        let private_key = fixture_private_key();
        let (result, out_signed_ptr, out_signed_len, out_hash) = call_asset_transaction_encoder(
            encoder,
            &chain,
            &authority,
            creation_time_ms,
            Some(ttl_ms),
            Some(nonce),
            &asset_definition,
            &quantity,
            &destination,
            &private_key,
        );
        assert_eq!(result, 0, "{legacy_test}");
        assert_signed_hash_matches(out_hash, out_signed_ptr, out_signed_len);
        unsafe { free(out_signed_ptr.cast()) };
    }
}

#[test]
fn transfer_encoder_success() {
    let _guard = chain_guard();
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("bank", 1);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let destination = sample_destination("bank", 1);
    let wide = "340282366920938463463374607431768211456.25";
    for amount in ["10", "1.25", wide] {
        let quantity = cstring(amount);
        let (result, out_signed_ptr, out_signed_len, out_hash) = call_default_transfer_encoder(
            &chain,
            &authority,
            &asset_definition,
            &quantity,
            &destination,
            &private,
        );
        assert_eq!(result, 0, "canonical Quantity {amount:?} must encode");
        assert!(!out_signed_ptr.is_null());
        assert!(out_signed_len > 0);
        assert_ne!(out_hash, [0u8; 32], "hash should be populated");

        unsafe {
            free(out_signed_ptr.cast());
        }
    }
}

#[test]
fn asset_encoder_nonce_roundtrips() {
    let _guard = chain_guard();
    let chain = cstring("test-chain");
    let (authority, private_key) = sample_account("bank", 0);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let destination = sample_destination("bank", 1);
    // Each label is the former standalone test name, retained for failure diagnostics.
    for (legacy_test, encoder, nonce, quantity) in [
        (
            "transfer_encoder_nonce_roundtrip",
            AssetTransactionEncoderEntry::Default(
                connect_norito_encode_transfer_signed_transaction,
            ),
            17,
            "10",
        ),
        (
            "transfer_encoder_nonce_roundtrip_alg",
            AssetTransactionEncoderEntry::WithAlgorithm(
                connect_norito_encode_transfer_signed_transaction_alg,
            ),
            9,
            "10",
        ),
        (
            "mint_encoder_nonce_roundtrip",
            AssetTransactionEncoderEntry::Default(connect_norito_encode_mint_signed_transaction),
            21,
            "5",
        ),
        (
            "mint_encoder_nonce_roundtrip_alg",
            AssetTransactionEncoderEntry::WithAlgorithm(
                connect_norito_encode_mint_signed_transaction_alg,
            ),
            22,
            "5",
        ),
        (
            "burn_encoder_nonce_roundtrip",
            AssetTransactionEncoderEntry::Default(connect_norito_encode_burn_signed_transaction),
            23,
            "3",
        ),
        (
            "burn_encoder_nonce_roundtrip_alg",
            AssetTransactionEncoderEntry::WithAlgorithm(
                connect_norito_encode_burn_signed_transaction_alg,
            ),
            24,
            "3",
        ),
    ] {
        let quantity = cstring(quantity);
        let (result, out_signed_ptr, out_signed_len, _) = call_asset_transaction_encoder(
            encoder,
            &chain,
            &authority,
            1,
            None,
            Some(nonce),
            &asset_definition,
            &quantity,
            &destination,
            &private_key,
        );
        assert_eq!(result, 0, "{legacy_test}");
        let signed = decode_signed(out_signed_ptr, out_signed_len);
        assert_eq!(
            signed.payload().nonce,
            NonZeroU32::new(nonce),
            "{legacy_test}"
        );
        unsafe { free(out_signed_ptr.cast()) };
    }
}

#[test]
fn transfer_encoder_invalid_nonce() {
    let _guard = chain_guard();
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("bank", 0);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let quantity = cstring("10");
    let destination = sample_destination("bank", 1);
    let (result, out_signed_ptr, out_signed_len, _) = call_asset_transaction_encoder(
        AssetTransactionEncoderEntry::Default(connect_norito_encode_transfer_signed_transaction),
        &chain,
        &authority,
        1,
        None,
        Some(0),
        &asset_definition,
        &quantity,
        &destination,
        &private,
    );
    assert_eq!(result, ERR_INVALID_NONCE);
    assert!(out_signed_ptr.is_null());
    assert_eq!(out_signed_len, 0);
}

#[test]
fn transfer_encoder_requires_typed_sponsor_payment() {
    let _guard = chain_guard();
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("bank", 0);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let quantity = cstring("10");
    let destination = sample_destination("bank", 1);
    let sponsor_account = sample_destination("paynet", 2);
    let sponsor_literal = sponsor_account.to_str().expect("utf8 sponsor account");
    let fee_payment = format!(
        r#"{{"payer":"sponsor","value":{{"program_id":{{"sponsor":"{sponsor_literal}","name":"wallet"}},"program_revision":3,"charge_limits":[],"gas_limit":null}}}}"#
    );
    let mut out_signed_ptr: *mut u8 = ptr::null_mut();
    let mut out_signed_len: c_ulong = 0;
    let mut out_hash = [0u8; 32];
    let result = unsafe {
        connect_norito_encode_transfer_signed_transaction(
            chain.as_ptr(),
            chain.as_bytes().len() as c_ulong,
            authority.as_ptr(),
            authority.as_bytes().len() as c_ulong,
            1,
            0,
            0,
            0,
            0,
            asset_definition.as_ptr(),
            asset_definition.as_bytes().len() as c_ulong,
            quantity.as_ptr(),
            quantity.as_bytes().len() as c_ulong,
            destination.as_ptr(),
            destination.as_bytes().len() as c_ulong,
            fee_payment.as_ptr(),
            fee_payment.len() as c_ulong,
            private.as_ptr(),
            private.len() as c_ulong,
            &mut out_signed_ptr,
            &mut out_signed_len,
            out_hash.as_mut_ptr(),
            out_hash.len() as c_ulong,
        )
    };
    assert_eq!(result, 0, "expected success");
    let signed = decode_signed(out_signed_ptr, out_signed_len);
    let (program_id, revision) = signed
        .fee_payment_intent()
        .sponsor_program()
        .expect("typed sponsor program");
    assert_eq!(program_id.to_string(), format!("{sponsor_literal}/wallet"));
    assert_eq!(revision, 3);
    assert!(signed.metadata().is_empty());
    unsafe {
        free(out_signed_ptr as *mut _);
    }
}

#[test]
fn shield_encoder_accepts_valid_confidential_payload() {
    let _guard = chain_guard();
    for algorithm in [None, Some(Algorithm::Ed25519)] {
        let (result, out_signed_ptr, out_signed_len, out_hash) =
            call_shield_encoder(&[0x07; 32], &[0x09, 0x0A], algorithm);
        assert_eq!(result, 0, "expected shield encoder success");
        assert!(!out_signed_ptr.is_null());
        assert!(out_signed_len > 0);
        assert_ne!(out_hash, [0u8; 32]);
        unsafe {
            free(out_signed_ptr as *mut _);
        }
    }
}

#[test]
fn shield_and_payload_encoders_reject_malformed_confidential_payloads() {
    let _guard = chain_guard();
    for (label, ephemeral, ciphertext) in [
        ("low-order ephemeral key", [0; 32], &[0x09, 0x0A][..]),
        ("empty ciphertext", [0x07; 32], &[][..]),
    ] {
        for algorithm in [None, Some(Algorithm::Ed25519)] {
            let (status, out_ptr, out_len, hash) =
                call_shield_encoder(&ephemeral, ciphertext, algorithm);
            assert_eq!(status, ERR_CONFIDENTIAL_PAYLOAD, "{label}");
            assert!(out_ptr.is_null(), "{label}");
            assert_eq!(out_len, 0, "{label}");
            assert_eq!(hash, [0; 32], "{label}");
        }
        let (status, out_ptr, out_len) = call_confidential_payload_encoder(&ephemeral, ciphertext);
        assert_eq!(status, -3, "{label}");
        assert!(out_ptr.is_null(), "{label}");
        assert_eq!(out_len, 0, "{label}");
    }
}

#[test]
fn confidential_payload_encoder_accepts_valid_payload() {
    let (result, out_ptr, out_len) = call_confidential_payload_encoder(&[0x07; 32], &[0x09, 0x0A]);
    assert_eq!(result, 0);
    assert!(!out_ptr.is_null());
    let encoded = unsafe { slice::from_raw_parts(out_ptr, out_len as usize) };
    assert_eq!(encoded[0], CONFIDENTIAL_ENCRYPTED_PAYLOAD_V1);
    assert_eq!(&encoded[1..33], &[0x07; 32]);
    assert_eq!(&encoded[33..57], &[0x44; 24]);
    assert_eq!(encoded[57], 2);
    assert_eq!(&encoded[58..], &[0x09, 0x0A]);
    unsafe {
        free(out_ptr as *mut _);
    }
}

#[test]
fn connect_generate_keypair_private_output_derives_public_key() {
    let mut public_key = [0_u8; 32];
    let mut private_key = [0_u8; 32];

    let result = unsafe {
        connect_norito_connect_generate_keypair(public_key.as_mut_ptr(), private_key.as_mut_ptr())
    };

    assert_eq!(result, 0);
    assert!(public_key.iter().any(|&byte| byte != 0));
    assert!(private_key.iter().any(|&byte| byte != 0));

    let mut derived_public_key = [0_u8; 32];
    let result = unsafe {
        connect_norito_connect_public_from_private(
            private_key.as_ptr(),
            derived_public_key.as_mut_ptr(),
        )
    };

    assert_eq!(result, 0);
    assert_eq!(derived_public_key, public_key);
}

#[test]
fn connect_derive_keys_rejects_low_order_peer_public_key() {
    let local_private_key = [0x01_u8; 32];
    let low_order_peer_public_key = [0x00_u8; 32];
    let session_id = [0x02_u8; 32];
    let mut app_key = [0xA5_u8; 32];
    let mut wallet_key = [0x5A_u8; 32];

    let result = unsafe {
        connect_norito_connect_derive_keys(
            local_private_key.as_ptr(),
            low_order_peer_public_key.as_ptr(),
            session_id.as_ptr(),
            app_key.as_mut_ptr(),
            wallet_key.as_mut_ptr(),
        )
    };

    assert_eq!(result, -2);
    assert_eq!(app_key, [0xA5_u8; 32]);
    assert_eq!(wallet_key, [0x5A_u8; 32]);
}

fn call_zk_transfer_encoder(proof_json: &str) -> (c_int, *mut u8, c_ulong, [u8; 32]) {
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("bank", 0);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let inputs = [0x11_u8; 32];
    let outputs = [0x22_u8; 32];
    let proof = cstring(proof_json);
    let mut out_signed_ptr: *mut u8 = ptr::null_mut();
    let mut out_signed_len: c_ulong = 0;
    let mut out_hash = [0u8; 32];
    let result = unsafe {
        connect_norito_encode_zk_transfer_signed_transaction(
            chain.as_ptr(),
            chain.as_bytes().len() as c_ulong,
            authority.as_ptr(),
            authority.as_bytes().len() as c_ulong,
            1,
            0,
            0,
            asset_definition.as_ptr(),
            asset_definition.as_bytes().len() as c_ulong,
            inputs.as_ptr(),
            inputs.len() as c_ulong,
            outputs.as_ptr(),
            outputs.len() as c_ulong,
            proof.as_ptr(),
            proof.as_bytes().len() as c_ulong,
            ptr::null(),
            0,
            AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
            AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
            private.as_ptr(),
            private.len() as c_ulong,
            &mut out_signed_ptr,
            &mut out_signed_len,
            out_hash.as_mut_ptr(),
            out_hash.len() as c_ulong,
        )
    };
    (result, out_signed_ptr, out_signed_len, out_hash)
}

#[test]
fn zk_transfer_encoder_success() {
    let _guard = chain_guard();
    let proof_json = proof_attachment_json("groth16", "AA==", &proof_bytes_hash_hex(&[0_u8]));
    let (result, out_signed_ptr, out_signed_len, out_hash) = call_zk_transfer_encoder(&proof_json);
    assert_eq!(result, 0, "expected success");
    assert!(!out_signed_ptr.is_null());
    assert!(out_signed_len > 0);
    assert_ne!(out_hash, [0u8; 32], "hash should be populated");
    unsafe {
        free(out_signed_ptr as *mut _);
    }
}

#[test]
fn unshield_encoder_path_preserves_private_change_outputs() {
    let _guard = chain_guard();
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let (authority, private) = sample_account("bank", 1);
    let authority =
        parse_account_id(authority.to_str().expect("account").to_owned()).expect("parse authority");
    let private_key =
        parse_private_key_with_algorithm(&private, Algorithm::Ed25519).expect("parse private key");
    let asset_definition =
        parse_asset_definition(asset_definition_literal("bank", "usd")).expect("asset");
    let destination = authority.clone();
    let input = [0x11_u8; 32];
    let output = [0x22_u8; 32];
    let proof_json = proof_attachment_json("groth16", "AA==", &proof_bytes_hash_hex(&[0_u8]));
    let proof = parse_proof_attachment_from_json_slice(proof_json.as_bytes()).expect("proof");

    let (signed_bytes, hash_bytes) = encode_asset_transaction_with_nonce_and_metadata(
        chain_id,
        authority,
        1,
        None,
        None,
        FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
        private_key,
        || {
            let instruction = zk::Unshield::new_with_outputs(
                asset_definition,
                destination,
                7_u128,
                vec![input],
                vec![output],
                proof,
                Some([0x33_u8; 32]),
            );
            Executable::from([InstructionBox::from(instruction)])
        },
    )
    .expect("encode unshield signed transaction");
    let signed = decode_signed_transaction(&signed_bytes).expect("decode signed transaction");
    assert_eq!(hash_bytes, *signed.hash().as_ref());
    match signed.instructions() {
        Executable::Instructions(instructions) => {
            assert_eq!(instructions.len(), 1);
            let unshield = instructions[0]
                .as_any()
                .downcast_ref::<zk::Unshield>()
                .expect("unshield instruction");
            assert_eq!(unshield.inputs, vec![input]);
            assert_eq!(unshield.outputs, vec![output]);
            assert_eq!(unshield.root_hint, Some([0x33_u8; 32]));
        }
        other => panic!("unexpected executable: {other:?}"),
    }
}

#[test]
fn zk_transfer_encoder_rejects_noncanonical_proof_fields() {
    let _guard = chain_guard();
    // Each label is the former standalone test name, retained for failure diagnostics.
    for (legacy_test, proof_json) in [
        (
            "zk_transfer_encoder_rejects_legacy_inline_vk_field",
            r#"{"backend":"groth16","proof_b64":"AA==","vk_ref":{"backend":"groth16","name":"vk1"},"verifyingKeyInline":{"backend":"groth16","bytes_b64":"AQID"}}"#,
        ),
        (
            "zk_transfer_encoder_rejects_proof_backend_mismatch",
            r#"{"backend":"halo2/ipa","proof_backend":"stark/fri","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"}}"#,
        ),
        (
            "zk_transfer_encoder_rejects_vk_ref_backend_mismatch",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"stark/fri","name":"vk1"}}"#,
        ),
        (
            "zk_transfer_encoder_rejects_vk_reference_shadow_field",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"},"vk_reference":{"backend":"halo2/ipa","name":"shadow"}}"#,
        ),
        (
            "zk_transfer_encoder_rejects_nested_vk_ref_shadow_field",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1","vk_reference":"shadow"}}"#,
        ),
    ] {
        let (result, out_signed_ptr, out_signed_len, out_hash) =
            call_zk_transfer_encoder(proof_json);
        assert_eq!(result, ERR_PROOF_ATTACHMENT, "{legacy_test}");
        assert!(out_signed_ptr.is_null(), "{legacy_test}");
        assert_eq!(out_signed_len, 0, "{legacy_test}");
        assert_eq!(out_hash, [0u8; 32], "{legacy_test}");
    }
}

#[test]
fn proof_attachment_json_rejects_legacy_inline_vk_field() {
    for field in [
        "vk_inline",
        "vkInline",
        "verifyingKeyInline",
        "verifying_key_inline",
    ] {
        let json = format!(
            r#"{{"backend":"groth16","proof_b64":"AA==","vk_ref":{{"backend":"groth16","name":"vk1"}},"{field}":{{"backend":"groth16","bytes_b64":"AQID"}}}}"#
        );
        let err = parse_proof_attachment_test_json(&json)
            .expect_err("legacy inline verifying-key field rejected");
        assert!(matches!(err, BridgeError::ProofAttachment));
    }
}

#[test]
fn proof_attachment_json_accepts_matching_envelope_hash() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let json = proof_attachment_json("halo2/ipa", "AA==", &envelope_hash_hex);
    let attachment =
        parse_proof_attachment_test_json(&json).expect("matching envelope hash should parse");
    assert_eq!(attachment.envelope_hash, Some(Hash::new([0_u8]).into()));
}

#[test]
fn proof_attachment_json_accepts_typed_lane_privacy_and_marks_raw_siblings() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let lane = lane_privacy_json(1, &[Some(vec![0x22; 32]), Some(vec![0x44; 32])]);
    let mut json = proof_attachment_json("halo2/ipa", "AA==", &envelope_hash_hex);
    json.insert_str(json.len() - 1, &format!(r#", "lane_privacy":{lane}"#));
    let attachment = parse_proof_attachment_test_json(&json).expect("typed lane privacy");
    let lane = attachment.lane_privacy.expect("lane privacy attachment");
    let iroha_data_model::nexus::LanePrivacyWitness::Merkle(witness) = lane.witness;
    assert_eq!(witness.proof.leaf_index(), 1);
    assert_eq!(witness.proof.audit_path().len(), 2);
    for sibling in witness.proof.audit_path() {
        let sibling = sibling.as_ref().expect("complete lane path");
        assert_eq!(sibling.as_ref()[31] & 1, 1);
    }
}

#[test]
fn lane_privacy_json_rejects_incomplete_impossible_and_oversized_paths() {
    let sibling = Some(vec![0x22; 32]);
    let too_deep = vec![sibling.clone(); LANE_PRIVACY_MAX_MERKLE_DEPTH_V1 + 1];
    let cases = [
        lane_privacy_json(0, &[]),
        lane_privacy_json(0, &[None]),
        lane_privacy_json(2, std::slice::from_ref(&sibling)),
        lane_privacy_json(0, &[Some(vec![0x22; 31])]),
        lane_privacy_json(0, &too_deep),
        lane_privacy_json(0, std::slice::from_ref(&sibling)).replacen(
            r#""proof":{"#,
            r#""shadow":0,"proof":{"#,
            1,
        ),
        lane_privacy_json(0, std::slice::from_ref(&sibling)).replacen(
            r#""merkle""#,
            r#""snark""#,
            1,
        ),
    ];
    for lane in cases {
        let json = proof_attachment_json_with_lane(&lane);
        let error = parse_proof_attachment_test_json(&json)
            .expect_err("malformed lane privacy path must reject");
        assert!(matches!(error, BridgeError::ProofAttachment));
    }
}

#[test]
fn proof_attachment_base64_is_canonical_and_bounded_before_use() {
    assert_eq!(
        decode_canonical_bounded_base64("AA==", 1).expect("canonical one byte"),
        vec![0]
    );
    assert_eq!(
        decode_canonical_bounded_base64("AAA=", 2).expect("canonical two bytes"),
        vec![0, 0]
    );
    for (value, maximum) in [
        ("AAAA", 2),
        ("AB==", 1),
        ("AAB=", 2),
        ("AA==\n", 1),
        ("AA=A", 3),
        ("AA_-", 3),
    ] {
        assert!(
            decode_canonical_bounded_base64(value, maximum).is_err(),
            "base64 {value:?} with maximum {maximum} must reject"
        );
    }
}

#[test]
fn proof_attachment_json_input_is_bounded_before_parsing() {
    assert_eq!(
        PROOF_ATTACHMENT_JSON_MAX_BASE64_BYTES_V1,
        PROOF_BOX_MAX_ENCODED_BYTES_V1.div_ceil(3) * 4
    );
    assert!(!proof_attachment_json_length_is_valid(0));
    assert!(proof_attachment_json_length_is_valid(
        PROOF_ATTACHMENT_JSON_MAX_BYTES_V1
    ));
    assert!(!proof_attachment_json_length_is_valid(
        PROOF_ATTACHMENT_JSON_MAX_BYTES_V1
            .checked_add(1)
            .expect("JSON limit has a successor")
    ));

    let byte = b'{';
    let oversized = c_ulong::try_from(PROOF_ATTACHMENT_JSON_MAX_BYTES_V1 + 1)
        .expect("proof attachment JSON limit fits the C ABI length");
    assert!(matches!(
        parse_proof_attachment_from_json_bytes((&byte as *const u8).cast(), oversized),
        Err(BridgeError::ProofAttachment)
    ));
}

#[test]
fn proof_attachment_json_small_schema_strings_are_prebounded() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let oversized_identifier = "a".repeat(VERIFYING_KEY_ID_MAX_FIELD_BYTES + 1);
    let oversized_kind = "m".repeat(17);
    let lane = lane_privacy_json(0, &[Some(vec![0x22; 32])]);

    let cases = [
        proof_attachment_json(&oversized_identifier, "AA==", &envelope_hash_hex),
        format!(
            r#"{{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{{"backend":"halo2/ipa","name":"{oversized_identifier}"}},"envelope_hash_hex":"{envelope_hash_hex}"}}"#
        ),
        proof_attachment_json("halo2/ipa", "AA==", &format!("{envelope_hash_hex}0")),
        proof_attachment_json_with_lane(&lane.replacen("merkle", &oversized_kind, 1)),
    ];

    for json in cases {
        assert!(
            parse_proof_attachment_test_json(&json).is_err(),
            "oversized semantic string must reject before retention"
        );
    }
}

#[test]
fn proof_attachment_json_streaming_parser_rejects_types_duplicates_and_nulls() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let numeric_payload = "0,".repeat(16_384);
    let cases = [
        format!(
            r#"{{"backend":"halo2/ipa","proof_b64":[{numeric_payload}0],"vk_ref":{{"backend":"halo2/ipa","name":"vk1"}},"envelope_hash_hex":"{envelope_hash_hex}"}}"#
        ),
        format!(
            r#"{{"backend":"halo2/ipa","backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{{"backend":"halo2/ipa","name":"vk1"}},"envelope_hash_hex":"{envelope_hash_hex}"}}"#
        ),
        format!(
            r#"{{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{{"backend":"halo2/ipa","backend":"halo2/ipa","name":"vk1"}},"envelope_hash_hex":"{envelope_hash_hex}"}}"#
        ),
        format!(
            r#"{{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{{"backend":"halo2/ipa","name":"vk1"}},"envelope_hash_hex":"{envelope_hash_hex}","lane_privacy":null}}"#
        ),
    ];
    for json in cases {
        assert!(
            parse_proof_attachment_test_json(&json).is_err(),
            "adversarial JSON must reject"
        );
    }
}

#[test]
fn proof_attachment_json_streaming_parser_rejects_trailing_commas_at_every_object_depth() {
    fn insert_before_closing_brace(value: &str, closing_from_end: usize) -> String {
        let position = value
            .char_indices()
            .rev()
            .filter_map(|(index, character)| (character == '}').then_some(index))
            .nth(closing_from_end - 1)
            .expect("requested object depth exists");
        let mut mutated = value.to_owned();
        mutated.insert(position, ',');
        mutated
    }

    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let plain = proof_attachment_json("halo2/ipa", "AA==", &envelope_hash_hex);
    let sibling = Some(vec![0x22; 32]);
    let lane = lane_privacy_json(0, std::slice::from_ref(&sibling));

    let mut cases = vec![
        insert_before_closing_brace(&plain, 1),
        plain.replacen(r#""name":"vk1"}"#, r#""name":"vk1",}"#, 1),
    ];
    // From the end of the isolated lane object these are respectively the
    // lane, witness, payload, and Merkle-proof object boundaries.
    for closing_from_end in 1..=4 {
        let malformed_lane = insert_before_closing_brace(&lane, closing_from_end);
        cases.push(proof_attachment_json_with_lane(&malformed_lane));
    }

    for json in cases {
        assert!(
            parse_proof_attachment_test_json(&json).is_err(),
            "trailing object comma must reject: {json}"
        );
    }
}

#[test]
fn proof_attachment_json_streaming_parser_is_order_independent_and_path_bounded() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let reordered = format!(
        r#"{{"envelope_hash_hex":"{envelope_hash_hex}","vk_ref":{{"name":"vk1","backend":"halo2/ipa"}},"proof_b64":"AA==","backend":"halo2/ipa"}}"#
    );
    parse_proof_attachment_test_json(&reordered).expect("field order is not semantic");

    let sibling = Some(vec![0x22; 32]);
    let maximum_path = vec![sibling.clone(); LANE_PRIVACY_MAX_MERKLE_DEPTH_V1];
    let maximum_lane = lane_privacy_json(0, &maximum_path);
    parse_proof_attachment_test_json(&proof_attachment_json_with_lane(&maximum_lane))
        .expect("maximum-depth complete path must parse");

    let oversized_path = vec![sibling; LANE_PRIVACY_MAX_MERKLE_DEPTH_V1 + 1];
    let oversized_lane = lane_privacy_json(0, &oversized_path);
    assert!(
        parse_proof_attachment_test_json(&proof_attachment_json_with_lane(&oversized_lane))
            .is_err()
    );
}

#[test]
fn proof_attachment_jni_proof_json_is_bounded_before_copy() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let implementation = source
        .split_once("fn java_native_encode_unshield_signed_transaction(")
        .expect("unshield JNI helper remains present")
        .1
        .split_once("\n}\n\n#[cfg(")
        .expect("unshield JNI helper remains discrete")
        .0;
    assert!(implementation.contains("read_java_byte_array_bounded("));
    assert!(implementation.contains("PROOF_ATTACHMENT_JSON_MAX_BYTES_V1"));
    assert!(!implementation.contains("read_java_byte_array(env, &proof_json"));
}

#[test]
fn proof_attachment_json_rejects_noncanonical_schema_fields() {
    for (label, json) in [
        (
            "missing envelope hash",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"}}"#,
        ),
        (
            "retired proof_backend field",
            r#"{"backend":"halo2/ipa","proof_backend":"stark/fri","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"}}"#,
        ),
        (
            "short vk commitment",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"},"vk_commitment_hex":"abcd"}"#,
        ),
        (
            "verifying-key backend mismatch",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"stark/fri","name":"vk1"}}"#,
        ),
        (
            "top-level verifying-key shadow",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"},"vk_reference":{"backend":"halo2/ipa","name":"shadow"}}"#,
        ),
        (
            "nested verifying-key shadow",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1","vk_reference":"shadow"}}"#,
        ),
        (
            "blank verifying-key name",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"   "}}"#,
        ),
        (
            "blank proof backend",
            r#"{"backend":"   ","proof_b64":"AA==","vk_ref":{"backend":"halo2/ipa","name":"vk1"}}"#,
        ),
        (
            "blank verifying-key backend",
            r#"{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{"backend":"   ","name":"vk1"}}"#,
        ),
    ] {
        assert_proof_attachment_json_rejected(label, json);
    }
}

#[test]
fn proof_attachment_json_rejects_forged_envelope_hash() {
    let forged_hash = hex::encode([0x11_u8; 32]);
    let json = proof_attachment_json("halo2/ipa", "AA==", &forged_hash);
    assert_proof_attachment_json_rejected("forged envelope hash", &json);
}

#[test]
fn proof_attachment_json_rejects_noncanonical_envelope_hash_hex() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    for noncanonical in [
        envelope_hash_hex.to_uppercase(),
        format!("0x{envelope_hash_hex}"),
        format!(" {envelope_hash_hex}"),
    ] {
        let json = proof_attachment_json("halo2/ipa", "AA==", &noncanonical);
        assert_proof_attachment_json_rejected("noncanonical envelope hash", &json);
    }
}

#[test]
fn proof_attachment_json_rejects_zero_vk_commitment() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    let mut json = proof_attachment_json("halo2/ipa", "AA==", &envelope_hash_hex);
    json.insert_str(
            json.len() - 1,
            r#","vk_commitment_hex":"0000000000000000000000000000000000000000000000000000000000000000""#,
        );
    assert_proof_attachment_json_rejected("zero verifying-key commitment", &json);
}

#[test]
fn proof_attachment_json_rejects_empty_proof_bytes() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[]);
    let json = proof_attachment_json("halo2/ipa", "", &envelope_hash_hex);
    assert_proof_attachment_json_rejected("empty proof bytes", &json);
}

#[test]
fn proof_attachment_json_rejects_non_string_vk_commitment() {
    let envelope_hash_hex = proof_bytes_hash_hex(&[0_u8]);
    for non_string in ["null", "false", "0", "[]", "{}"] {
        let json = format!(
            r#"{{"backend":"halo2/ipa","proof_b64":"AA==","vk_ref":{{"backend":"halo2/ipa","name":"vk1"}},"vk_commitment_hex":{non_string},"envelope_hash_hex":"{envelope_hash_hex}"}}"#
        );
        assert_proof_attachment_json_rejected("non-string verifying-key commitment", &json);
    }
}

#[test]
fn transfer_encoder_invalid_quantity() {
    let _guard = chain_guard();
    let chain = cstring("test-chain");
    let (authority, private) = sample_account("bank", 0);
    let asset_definition = asset_definition_cstring("bank", "usd");
    let destination = sample_destination("bank", 1);
    let oversized = format!("1{}", "0".repeat(200));
    for amount in ["NaN", "-1", "01", "1.0", "+1", " 1", "1 ", "1e3"]
        .into_iter()
        .map(str::to_owned)
        .chain(core::iter::once(oversized))
    {
        let quantity = cstring(&amount);
        let (result, out_signed_ptr, out_signed_len, out_hash) = call_default_transfer_encoder(
            &chain,
            &authority,
            &asset_definition,
            &quantity,
            &destination,
            &private,
        );
        assert_eq!(
            result, ERR_QUANTITY_PARSE,
            "invalid public Quantity {amount:?} must be rejected"
        );
        assert!(out_signed_ptr.is_null());
        assert_eq!(out_signed_len, 0);
        assert_eq!(out_hash, [0u8; 32], "hash should remain unchanged");
    }
}

fn call_multisig_register_encoder(
    authority_domain: &str,
    authority_seed: u8,
    spec: &CString,
) -> (c_int, *mut u8, c_ulong) {
    let chain = cstring("test-chain");
    let (authority, private) = sample_account(authority_domain, authority_seed);
    let scoped_account = cstring(authority.to_str().unwrap());
    let mut out_signed_ptr = ptr::null_mut();
    let mut out_signed_len = 0;
    let mut out_hash = [0_u8; 32];
    let result = unsafe {
        connect_norito_encode_multisig_register_signed_transaction(
            chain.as_ptr(),
            chain.as_bytes().len() as c_ulong,
            authority.as_ptr(),
            authority.as_bytes().len() as c_ulong,
            1,
            0,
            0,
            spec.as_ptr(),
            spec.as_bytes().len() as c_ulong,
            scoped_account.as_ptr(),
            scoped_account.as_bytes().len() as c_ulong,
            AUTHORITY_FEE_PAYMENT_JSON.as_ptr(),
            AUTHORITY_FEE_PAYMENT_JSON.len() as c_ulong,
            private.as_ptr(),
            private.len() as c_ulong,
            &mut out_signed_ptr,
            &mut out_signed_len,
            out_hash.as_mut_ptr(),
            out_hash.len() as c_ulong,
        )
    };
    (result, out_signed_ptr, out_signed_len)
}

#[test]
fn multisig_register_encoder_success() {
    let _guard = chain_guard();
    let member_a_str = sample_destination("default", 2);
    let member_b_str = sample_destination("default", 3);
    let member_a = AccountId::parse_encoded(member_a_str.to_str().unwrap())
        .expect("member A account id")
        .into_account_id();
    let member_b = AccountId::parse_encoded(member_b_str.to_str().unwrap())
        .expect("member B account id")
        .into_account_id();
    let mut members = BTreeMap::new();
    members.insert(member_a, 2);
    members.insert(member_b, 1);
    let spec = MultisigSpec::new(
        members,
        NonZeroU16::new(2).unwrap(),
        NonZeroU64::new(60_000).unwrap(),
    );
    let spec_json =
        norito::json::to_string(&norito::json::value::to_value(&spec).expect("spec json value"))
            .expect("spec json");
    let spec_c = cstring(&spec_json);
    let (result, out_signed_ptr, out_signed_len) =
        call_multisig_register_encoder("default", 0, &spec_c);

    assert_eq!(result, 0, "expected success");
    assert!(!out_signed_ptr.is_null());
    assert!(out_signed_len > 0);

    unsafe { free(out_signed_ptr as *mut _) };
}

#[test]
fn multisig_register_encoder_invalid_spec() {
    let _guard = chain_guard();
    let invalid_spec = cstring("{}");
    let (result, out_signed_ptr, _) = call_multisig_register_encoder("bank", 0, &invalid_spec);

    assert_ne!(result, 0, "expected failure for invalid spec");
    assert!(out_signed_ptr.is_null());
}
