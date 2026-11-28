//! Known-answer and cross-provider checks for P2P ChaCha20-Poly1305 records.

use super::*;
use hex_literal::hex;

#[test]
fn transport_matches_rfc8439_section_2_8_2() {
    let key = hex!("808182838485868788898a8b8c8d8e8f 909192939495969798999a9b9c9d9e9f");
    let nonce = hex!("070000004041424344454647");
    let aad = hex!("50515253c0c1c2c3c4c5c6c7");
    let message = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let expected = hex!(
        "d31a8d34648e60db7b86afbc53ef7ec2 a4aded51296e08fea9e2b5a736ee62d6
         3dbea45e8ca9671282fafb69da92728b 1a71de0a9e060b2905d6a5b67ecd3b36
         92ddbd7f2d778b8c9803aee328091b58 fab324e4fad675945585808b4831d7bc
         3ff4def08e4b7a9de576d26586cec64b 6116
         1ae10b594f09e26a7e902ecbd0600691"
    );
    let cipher = SymmetricEncryptor::<TransportChaCha20Poly1305>::new_with_key(key).unwrap();
    assert_eq!(
        cipher.encrypt(&nonce[..], &aad[..], &message[..]).unwrap(),
        expected
    );
    assert_eq!(
        cipher.decrypt(&nonce[..], &aad[..], &expected[..]).unwrap(),
        message.as_slice()
    );
}

#[test]
fn transport_and_rustcrypto_open_each_others_records_and_reject_tampering() {
    let key = [0x96; 32];
    let transport = SymmetricEncryptor::<TransportChaCha20Poly1305>::new_with_key(key).unwrap();
    let portable = SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key).unwrap();
    for len in [0_usize, 1, 15, 16, 17, 63, 64, 65, 255, 256, 257, 65_537] {
        let payload: Vec<u8> = (0_u8..=u8::MAX).cycle().take(len).collect();
        let mut nonce = [0x38; 12];
        nonce[4..].copy_from_slice(&u64::try_from(len).unwrap().to_le_bytes());
        let aad = if len == 0 {
            &b""[..]
        } else {
            &b"record header"[..]
        };
        let from_portable = portable.encrypt(&nonce[..], aad, &payload).unwrap();
        let from_transport = transport.encrypt(&nonce[..], aad, &payload).unwrap();
        assert_eq!(from_transport, from_portable);
        assert_eq!(
            portable.decrypt(&nonce[..], aad, &from_transport).unwrap(),
            payload
        );
        assert_eq!(
            transport.decrypt(&nonce[..], aad, &from_portable).unwrap(),
            payload
        );
        assert!(
            transport
                .decrypt(&nonce[..], b"wrong", &from_portable)
                .is_err()
        );
        let mut wrong_nonce = nonce;
        wrong_nonce[0] ^= 1;
        assert!(
            transport
                .decrypt(&wrong_nonce[..], aad, &from_portable)
                .is_err()
        );
        let mut changed = from_portable;
        changed[len] ^= 1;
        assert!(transport.decrypt(&nonce[..], aad, &changed).is_err());
        if len != 0 {
            changed[len] ^= 1;
            changed[0] ^= 1;
            assert!(transport.decrypt(&nonce[..], aad, &changed).is_err());
        }
    }
}
