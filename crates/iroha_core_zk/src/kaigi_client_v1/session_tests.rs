use super::*;
use crate::kaigi_client_v1::KaigiClientErrorCodeV1 as Code;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use iroha_data_model::isi::{
    InstructionBox, instruction_wire_id,
    kaigi_session::{ClaimKaigiUsageV1, FundKaigiUsageV1, SetKaigiMediaKeyV1, SetKaigiTariffV1},
};
use norito::json::Value;

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/kaigi/session_instructions_v1.json"
    );
    norito::json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_else(|| panic!("{key}"))
}

fn base64(value: &Value, key: &str) -> Vec<u8> {
    BASE64.decode(text(value, key)).unwrap()
}

fn hexadecimal(value: &Value, key: &str) -> Vec<u8> {
    hex::decode(text(value, key)).unwrap()
}

fn instruction(fixture: &Value, name: &str) -> InstructionBox {
    let case = fixture["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| text(case, "name") == name)
        .unwrap();
    let frame = base64(case, "instruction");
    let decoded: InstructionBox = norito::decode_canonical(&frame).unwrap();
    assert_eq!(instruction_wire_id(&decoded), Some(text(case, "wire_id")));
    decoded
}

#[test]
fn the_media_key_id_is_the_hash_the_ledger_stores() {
    let fixture = fixture();
    let public_key = text(&fixture, "media_public_key");
    let id = kaigi_media_key_id_bytes_v1(public_key.as_bytes()).unwrap();
    assert_eq!(id.as_slice(), hexadecimal(&fixture, "media_key_id"));
    let installed = instruction(&fixture, "setMediaKey");
    let installed = installed
        .as_any()
        .downcast_ref::<SetKaigiMediaKeyV1>()
        .unwrap();
    assert_eq!(installed.media_key.unwrap().as_ref(), &id);

    // Any signature algorithm can sign media, so the ID covers long keys too.
    let long = KeyPair::from_seed(vec![9; 32], Algorithm::MlDsa)
        .public_key()
        .to_string();
    assert!(long.len() <= KAIGI_PUBLIC_KEY_MAX_BYTES_V1);
    assert_ne!(kaigi_media_key_id_bytes_v1(long.as_bytes()).unwrap(), id);
    for refused in [
        Vec::new(),
        vec![0xff; 4],
        public_key.to_lowercase().into_bytes(),
        public_key.as_bytes()[1..].to_vec(),
        vec![b'A'; KAIGI_PUBLIC_KEY_MAX_BYTES_V1 + 1],
    ] {
        let error = kaigi_media_key_id_bytes_v1(&refused).unwrap_err();
        assert_eq!(error.code(), Code::InvalidInput);
    }
}

#[test]
fn vouchers_match_the_shared_fixture_and_clear_their_key() {
    let fixture = fixture();
    let body = base64(&fixture, "voucher_body");
    let voucher = base64(&fixture, "voucher");
    // A fixed byte array that is a direct field takes its length and then its raw bytes. The SDKs
    // that write this frame themselves must not put a length before every byte.
    assert_eq!(voucher.len(), 250);
    assert!(voucher.ends_with(&hexadecimal(&fixture, "voucher_signature")));
    let public = hexadecimal(&fixture, "voucher_public_key");
    let mut seed = hexadecimal(&fixture, "voucher_seed");
    assert_eq!(
        kaigi_voucher_key_bytes_v1(&mut seed).unwrap().as_slice(),
        public
    );
    assert_eq!(seed, [0; 32]);
    assert_eq!(
        kaigi_voucher_digest_bytes_v1(&body).unwrap().as_slice(),
        hexadecimal(&fixture, "voucher_digest")
    );
    let mut seed = hexadecimal(&fixture, "voucher_seed");
    assert_eq!(
        sign_kaigi_voucher_bytes_v1(&body, &mut seed).unwrap(),
        voucher
    );
    assert_eq!(seed, [0; 32]);
    verify_kaigi_voucher_bytes_v1(&voucher, &public).unwrap();

    let claimed = instruction(&fixture, "claimUsage");
    let claimed = &claimed
        .as_any()
        .downcast_ref::<ClaimKaigiUsageV1>()
        .unwrap()
        .voucher;
    assert_eq!(norito::encode_canonical(claimed).unwrap(), voucher);
    assert_eq!(
        claimed.signature.as_slice(),
        hexadecimal(&fixture, "voucher_signature")
    );
    let funded = instruction(&fixture, "fundUsage");
    let funded = funded.as_any().downcast_ref::<FundKaigiUsageV1>().unwrap();
    assert_eq!(funded.voucher_key.as_slice(), public);
    assert_eq!(funded.instance, claimed.body.instance);
    let tariff = instruction(&fixture, "setTariff");
    let tariff = tariff.as_any().downcast_ref::<SetKaigiTariffV1>().unwrap();
    assert_eq!(funded.tariff, tariff.tariff);
    tariff.tariff.check().unwrap();
}

#[test]
fn unusable_voucher_keys_and_frames_are_refused_after_clearing_the_key() {
    let fixture = fixture();
    let body = base64(&fixture, "voucher_body");
    for size in [0, 31, 33] {
        let mut seed = vec![7; size];
        let error = sign_kaigi_voucher_bytes_v1(&body, &mut seed).unwrap_err();
        assert_eq!(error.code(), Code::InvalidInput);
        assert!(seed.iter().all(|byte| *byte == 0));
        let mut seed = vec![7; size];
        let error = kaigi_voucher_key_bytes_v1(&mut seed).unwrap_err();
        assert_eq!(error.code(), Code::InvalidInput);
        assert!(seed.iter().all(|byte| *byte == 0));
    }
    for (frame, code) in [
        (Vec::new(), Code::InvalidInput),
        (vec![0; KAIGI_VOUCHER_MAX_BYTES_V1 + 1], Code::InvalidInput),
        (body[1..].to_vec(), Code::InvalidStatement),
        ([&body[..], &[0]].concat(), Code::InvalidStatement),
        (base64(&fixture, "voucher"), Code::InvalidStatement),
    ] {
        let mut seed = [7; 32];
        let error = sign_kaigi_voucher_bytes_v1(&frame, &mut seed).unwrap_err();
        assert_eq!(error.code(), code);
        assert_eq!(seed, [0; 32]);
        let error = kaigi_voucher_digest_bytes_v1(&frame).unwrap_err();
        assert_eq!(error.code(), code);
    }
}

#[test]
fn every_shared_voucher_negative_is_refused_with_its_stable_code() {
    let fixture = fixture();
    let negatives = fixture["voucher_negatives"].as_array().unwrap();
    assert!(negatives.len() >= 11);
    for negative in negatives {
        let voucher = if negative["voucher"].is_null() {
            base64(&fixture, "voucher")
        } else {
            base64(negative, "voucher")
        };
        let key = if negative["voucher_key"].is_null() {
            hexadecimal(&fixture, "voucher_public_key")
        } else {
            hexadecimal(negative, "voucher_key")
        };
        let error = verify_kaigi_voucher_bytes_v1(&voucher, &key).unwrap_err();
        assert_eq!(
            i64::from(error.code() as i32),
            negative["code"].as_i64().unwrap(),
            "{}: {error}",
            text(negative, "name")
        );
    }
    // A claim for another call or network carries a genuine voucher of the same key.
    let claims = fixture["claim_negatives"].as_array().unwrap();
    assert_eq!(claims.len(), 2);
    for claim in claims {
        verify_kaigi_voucher_bytes_v1(
            &base64(claim, "voucher"),
            &hexadecimal(&fixture, "voucher_public_key"),
        )
        .unwrap();
    }
}
