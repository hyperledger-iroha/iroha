//! C boundary behavior over the shared fixture; proof rules are tested with the shared code.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use norito::json::Value;

fn load(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/kaigi")
        .join(name);
    norito::json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn fixture() -> Value {
    load("private_proofs_v1.json")
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_else(|| panic!("{key}"))
}

fn hexadecimal(value: &Value, key: &str) -> Vec<u8> {
    hex::decode(text(value, key)).unwrap()
}

fn outputs(case: &Value) -> Vec<u8> {
    ["commitment", "nullifier", "pre_roster_root"]
        .map(|key| hexadecimal(case, key))
        .concat()
}

/// Run one publishing export and take ownership of its buffer.
fn taken(call: impl FnOnce(*mut *mut u8, *mut usize) -> c_int) -> (c_int, Vec<u8>) {
    let mut out = ptr::dangling_mut::<u8>();
    let mut len = usize::MAX;
    let code = call(&raw mut out, &raw mut len);
    if len == 0 {
        assert!(out.is_null());
        return (code, Vec::new());
    }
    let bytes = unsafe { slice::from_raw_parts(out, len) }.to_vec();
    unsafe { crate::connect_norito_free(out) };
    (code, bytes)
}

fn derived(statement: &[u8], blinding: &[u8]) -> (c_int, Vec<u8>) {
    taken(|out, len| unsafe {
        connect_norito_kaigi_derive_v1(
            statement.as_ptr(),
            statement.len(),
            blinding.as_ptr(),
            blinding.len(),
            out,
            len,
        )
    })
}

fn verified(statement: &[u8], artifacts: &[u8], key: &[u8]) -> (c_int, Vec<u8>) {
    taken(|out, len| unsafe {
        connect_norito_kaigi_verify_v1(
            statement.as_ptr(),
            statement.len(),
            artifacts.as_ptr(),
            artifacts.len(),
            key.as_ptr(),
            key.len(),
            out,
            len,
        )
    })
}

#[test]
fn proving_returns_the_derived_outputs_and_a_proof_that_verifies() {
    assert_eq!(connect_norito_kaigi_proof_revision_v1(), 1);
    let fixture = fixture();
    let (code, keys) =
        taken(|out, len| unsafe { connect_norito_kaigi_verifying_key_hashes_v1(out, len) });
    assert_eq!(code, 0);
    assert_eq!(keys[..32], hexadecimal(&fixture, "authorization_key_hash"));
    assert_eq!(keys[32..], hexadecimal(&fixture, "usage_key_hash"));

    let join = &fixture["cases"][1];
    let statement = BASE64.decode(text(join, "statement")).unwrap();
    let blinding = hexadecimal(&fixture, "participant_blinding");
    assert_eq!(derived(&statement, &blinding), (0, outputs(join)));
    let (code, artifacts) = taken(|out, len| unsafe {
        connect_norito_kaigi_prove_v1(
            statement.as_ptr(),
            statement.len(),
            blinding.as_ptr(),
            blinding.len(),
            out,
            len,
        )
    });
    assert_eq!(code, 0);
    assert_eq!(artifacts[..96], outputs(join));
    assert_eq!(verified(&statement, &artifacts, &keys[..32]), (0, vec![]));
    let (code, text) = verified(&statement, &artifacts, &keys[32..]);
    assert_eq!(code, Code::KeyMismatch as c_int);
    assert!(String::from_utf8(text).unwrap().contains("verifying key"));
}

#[test]
fn refusals_publish_their_stable_code_and_text() {
    let fixture = fixture();
    let leave = &fixture["cases"][2];
    let statement = BASE64.decode(text(leave, "statement")).unwrap();
    let (code, message) = derived(&statement, &hexadecimal(&fixture, "wrong_blinding"));
    assert_eq!(code, Code::BlindingMismatch as c_int);
    assert!(
        String::from_utf8(message)
            .unwrap()
            .contains("activeCommitment")
    );
    let blinding = hexadecimal(&fixture, "participant_blinding");
    for (statement, blinding, expected) in [
        (&statement[..], &blinding[..31], Code::InvalidInput),
        (&statement[..], &[0; 32][..], Code::InvalidInput),
        (&statement[..], &[][..], Code::InvalidInput),
        (&statement[1..], &blinding[..], Code::InvalidStatement),
        (&[0; STATEMENT + 1][..], &blinding[..], Code::InvalidInput),
    ] {
        let (code, message) = derived(statement, blinding);
        assert_eq!(code, expected as c_int);
        assert!(!message.is_empty());
    }
}

#[test]
fn null_slots_and_wrong_blinding_buffers_are_refused_without_writes() {
    let mut len = 0;
    let mut out = ptr::null_mut();
    unsafe {
        assert_eq!(
            connect_norito_kaigi_verifying_key_hashes_v1(ptr::null_mut(), &raw mut len),
            crate::ERR_NULL_PTR
        );
        assert_eq!(
            connect_norito_kaigi_verifying_key_hashes_v1(&raw mut out, ptr::null_mut()),
            crate::ERR_NULL_PTR
        );
    }
    assert!(out.is_null());
    let (code, _) = taken(|out, len| unsafe {
        connect_norito_kaigi_derive_v1(ptr::null(), 1, ptr::null(), 32, out, len)
    });
    assert_eq!(code, Code::InvalidInput as c_int);

    let mut blinding = [0; 33];
    unsafe {
        assert_eq!(
            connect_norito_kaigi_blinding_generate_v1(ptr::null_mut(), 32),
            crate::ERR_NULL_PTR
        );
        for size in [31, 33] {
            assert_eq!(
                connect_norito_kaigi_blinding_generate_v1(blinding.as_mut_ptr(), size),
                Code::InvalidInput as c_int
            );
            assert_eq!(blinding, [0; 33]);
        }
        assert_eq!(
            connect_norito_kaigi_blinding_generate_v1(blinding.as_mut_ptr(), 32),
            0
        );
    }
    assert_ne!(blinding[..32], [0; 32]);
    assert_eq!(blinding[32], 0);
}

#[test]
fn a_panic_becomes_an_internal_refusal() {
    let failure = run::<()>(|| panic!("contained")).err().unwrap();
    assert_eq!(failure.code, Code::Internal as c_int);
    assert_eq!(failure.text, "native Kaigi boundary failed");
}

type OneInput = unsafe extern "C" fn(*const u8, usize, *mut *mut u8, *mut usize) -> c_int;
type TwoInputs =
    unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut *mut u8, *mut usize) -> c_int;

fn one(call: OneInput, input: &[u8]) -> (c_int, Vec<u8>) {
    taken(|out, len| unsafe { call(input.as_ptr(), input.len(), out, len) })
}

fn two(call: TwoInputs, first: &[u8], second: &[u8]) -> (c_int, Vec<u8>) {
    taken(|out, len| unsafe {
        call(
            first.as_ptr(),
            first.len(),
            second.as_ptr(),
            second.len(),
            out,
            len,
        )
    })
}

#[test]
fn media_key_ids_and_vouchers_match_the_shared_fixture() {
    let fixture = load("session_instructions_v1.json");
    let frame = |key: &str| BASE64.decode(text(&fixture, key)).unwrap();
    let bytes = |key: &str| hexadecimal(&fixture, key);
    let (seed, public) = (bytes("voucher_seed"), bytes("voucher_public_key"));
    assert_eq!(
        one(
            connect_norito_kaigi_media_key_id_v1,
            text(&fixture, "media_public_key").as_bytes()
        ),
        (0, bytes("media_key_id"))
    );
    assert_eq!(
        one(connect_norito_kaigi_voucher_key_v1, &seed),
        (0, public.clone())
    );
    assert_eq!(
        one(
            connect_norito_kaigi_voucher_digest_v1,
            &frame("voucher_body")
        ),
        (0, bytes("voucher_digest"))
    );
    let voucher = frame("voucher");
    assert_eq!(
        two(
            connect_norito_kaigi_voucher_sign_v1,
            &frame("voucher_body"),
            &seed
        ),
        (0, voucher.clone())
    );
    assert_eq!(
        two(connect_norito_kaigi_voucher_verify_v1, &voucher, &public),
        (0, vec![])
    );
}

#[test]
fn voucher_refusals_publish_their_stable_code_and_text() {
    let fixture = load("session_instructions_v1.json");
    let voucher = BASE64.decode(text(&fixture, "voucher")).unwrap();
    let body = BASE64.decode(text(&fixture, "voucher_body")).unwrap();
    let public = hexadecimal(&fixture, "voucher_public_key");
    let seed = hexadecimal(&fixture, "voucher_seed");
    let mut altered = voucher.clone();
    *altered.last_mut().unwrap() ^= 1;
    for ((code, message), expected) in [
        (
            two(connect_norito_kaigi_voucher_verify_v1, &voucher, &seed),
            Code::ProofRejected,
        ),
        (
            two(
                connect_norito_kaigi_voucher_verify_v1,
                &voucher,
                &public[1..],
            ),
            Code::InvalidInput,
        ),
        (
            two(connect_norito_kaigi_voucher_verify_v1, &altered, &public),
            Code::InvalidStatement,
        ),
        (
            two(connect_norito_kaigi_voucher_sign_v1, &body, &seed[1..]),
            Code::InvalidInput,
        ),
        (
            two(connect_norito_kaigi_voucher_sign_v1, &voucher, &seed),
            Code::InvalidStatement,
        ),
        (
            one(connect_norito_kaigi_voucher_key_v1, &[7; 33]),
            Code::InvalidInput,
        ),
        (
            one(connect_norito_kaigi_voucher_digest_v1, &[0; VOUCHER + 1]),
            Code::InvalidInput,
        ),
        (
            one(connect_norito_kaigi_media_key_id_v1, b"not a key"),
            Code::InvalidInput,
        ),
    ] {
        assert_eq!(code, expected as c_int);
        assert!(!message.is_empty());
    }
}
