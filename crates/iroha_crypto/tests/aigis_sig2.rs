//! Account key, wire encoding, and signature checks for Aigis-Sig2-SM3.
#![cfg(feature = "pqc")]

use iroha_crypto::{
    AIGIS_SIG2_PUBLIC_KEY_BYTES, AIGIS_SIG2_SIGNATURE_BYTES, Algorithm, ExposedPrivateKey, KeyPair,
    PrivateKey, PublicKey, Signature, verify_signature_borrowed,
};

const ALGORITHM: Algorithm = Algorithm::AigisSig2Sm3;

#[test]
fn aigis_seed_import_and_account_wire_roundtrip() {
    let pair = KeyPair::try_from_seed(vec![0x36; 64], ALGORITHM).unwrap();
    assert_eq!(
        KeyPair::try_from_seed(vec![0x36; 64], ALGORITHM).unwrap(),
        pair
    );
    let public = pair.public_key();
    let private = pair.private_key();
    let raw_seed = private.try_payload().unwrap();
    assert_eq!(raw_seed.len(), 32);
    assert_eq!(
        public.try_to_bytes().unwrap().1.len(),
        AIGIS_SIG2_PUBLIC_KEY_BYTES
    );
    let imported = PrivateKey::from_bytes(ALGORITHM, &raw_seed).unwrap();
    assert_eq!(KeyPair::from_private_key(imported).unwrap(), pair);
    let exposed = ExposedPrivateKey(private.clone()).to_string();
    assert_eq!(exposed.parse::<PrivateKey>().unwrap(), *private);
    assert_eq!(public.to_string().parse::<PublicKey>().unwrap(), *public);
    let frame = norito::encode_canonical(public).unwrap();
    assert_eq!(
        norito::decode_canonical::<PublicKey>(&frame).unwrap(),
        *public
    );
    assert!(PrivateKey::from_bytes(ALGORITHM, &[0; 32]).is_err());
    assert!(PrivateKey::from_bytes(ALGORITHM, &[1; 31]).is_err());
    assert!(KeyPair::try_from_seed(Vec::new(), ALGORITHM).is_err());
    assert!(KeyPair::try_from_seed(vec![0; 32], ALGORITHM).is_err());
}

#[test]
fn aigis_raw_seed_signs_the_pqmagic_account_fixture() {
    let fixture = include_bytes!("../../iroha_aigis/tests/fixtures/empty-context.bin");
    let (public_bytes, signature_bytes) = fixture.split_at(AIGIS_SIG2_PUBLIC_KEY_BYTES);
    let seed: [u8; 32] = std::array::from_fn(|index| index as u8);
    let pair =
        KeyPair::from_private_key(PrivateKey::from_bytes(ALGORITHM, &seed).unwrap()).unwrap();
    let message = b"Iroha Aigis-Sig2 SM3";

    assert_eq!(pair.public_key().to_bytes().1, public_bytes);
    let signature = Signature::try_new(pair.private_key(), message).unwrap();
    assert_eq!(signature.payload(), signature_bytes);
    verify_signature_borrowed(&signature, pair.public_key(), message).unwrap();
}

#[test]
fn aigis_account_verification_checks_message_key_and_encoding() {
    let pair = KeyPair::try_from_seed(vec![0x31; 32], ALGORITHM).unwrap();
    let other = KeyPair::try_from_seed(vec![0x32; 32], ALGORITHM).unwrap();
    let message = b"account transaction";
    let signature = Signature::try_new(pair.private_key(), message).unwrap();
    assert_eq!(signature.payload().len(), AIGIS_SIG2_SIGNATURE_BYTES);
    signature.verify(pair.public_key(), message).unwrap();
    verify_signature_borrowed(&signature, pair.public_key(), message).unwrap();
    assert!(signature.verify(other.public_key(), message).is_err());
    assert!(KeyPair::new(other.public_key().clone(), pair.private_key().clone()).is_err());
    assert!(verify_signature_borrowed(&signature, pair.public_key(), b"different").is_err());
    assert!(Signature::try_new_with_context(pair.private_key(), b"other", message).is_err());
    assert!(
        signature
            .verify_with_context(pair.public_key(), b"other", message)
            .is_err()
    );
    let mut malformed = signature.payload().to_vec();
    malformed.pop();
    let short = Signature::try_from_bytes(&malformed).unwrap();
    assert!(short.verify(pair.public_key(), message).is_err());
    let mut key = pair.public_key().to_bytes().1.to_vec();
    key[32] = 0xff;
    assert!(PublicKey::from_bytes(ALGORITHM, &key).is_err());
    assert!(PublicKey::from_bytes_for_decode(ALGORITHM, &key).is_err());
}

#[cfg(feature = "rand")]
#[test]
fn aigis_random_account_keys_sign() {
    let pair = KeyPair::try_random_with_algorithm(ALGORITHM).unwrap();
    Signature::try_new(pair.private_key(), b"random")
        .unwrap()
        .verify(pair.public_key(), b"random")
        .unwrap();
}
