//! Published AES-256-GCM output and the seal limit of a transport key.
use super::*;

const AAD: &[u8] = b"transport key limit";

fn transport() -> SymmetricEncryptor<Aes256Gcm> {
    SymmetricEncryptor::new_for_transport(&[0x36; 32]).unwrap()
}

fn sealed(encryptor: &SymmetricEncryptor<Aes256Gcm>) -> u64 {
    let seals = encryptor
        .seals
        .as_ref()
        .expect("transport keys count seals");
    seals.load(Ordering::Relaxed)
}

/// Test case 16 of McGrew and Viega, "The Galois/Counter Mode of Operation (GCM)".
#[test]
fn aes_256_gcm_matches_the_published_vector_in_both_backends() {
    let key = hex::decode("feffe9928665731c6d6a8f9467308308".repeat(2)).unwrap();
    let nonce = hex::decode("cafebabefacedbaddecaf888").unwrap();
    let aad = hex::decode("feedfacedeadbeeffeedfacedeadbeefabaddad2").unwrap();
    let plaintext = hex::decode(concat!(
        "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
        "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
    ))
    .unwrap();
    let expected = hex::decode(concat!(
        "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa",
        "8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662",
        "76fc6ece0f4e1768cddf8853bb2d551b",
    ))
    .unwrap();
    for encryptor in [
        SymmetricEncryptor::<Aes256Gcm>::new_with_key(&key).unwrap(),
        SymmetricEncryptor::<Aes256Gcm>::new_for_transport(&key).unwrap(),
    ] {
        let sealed = encryptor.encrypt(&nonce, &aad, &plaintext).unwrap();
        assert_eq!(sealed, expected);
        assert_eq!(encryptor.decrypt(&nonce, &aad, &sealed).unwrap(), plaintext);
    }
}

#[test]
fn transport_key_stops_sealing_at_its_limit_but_still_opens() {
    // Both ends of a session draw random nonces under one key.
    assert_eq!(TRANSPORT_SEAL_LIMIT * 2, 1 << 32);
    let first = transport();
    let second = first.clone();
    first
        .seals
        .as_ref()
        .unwrap()
        .store(TRANSPORT_SEAL_LIMIT - 2, Ordering::Relaxed);

    // Clones share one count, and the limit itself is usable.
    let mut last = vec![0; 12 + 4 + 16];
    first.encrypt_easy(AAD, b"next").unwrap();
    second.encrypt_easy_in_place(AAD, &mut last).unwrap();
    assert_eq!(sealed(&first), TRANSPORT_SEAL_LIMIT);

    let mut kept = b"previous output".to_vec();
    let mut unsealed = [0x71; 32];
    for encryptor in [&first, &second] {
        assert!(matches!(
            encryptor.encrypt_easy(AAD, b"next"),
            Err(Error::SealLimit)
        ));
        assert!(matches!(
            encryptor.encrypt_easy_into(AAD, b"next", &mut kept),
            Err(Error::SealLimit)
        ));
        assert!(matches!(
            encryptor.encrypt_easy_in_place(AAD, &mut unsealed),
            Err(Error::SealLimit)
        ));
    }
    assert_eq!(kept, b"previous output");
    assert_eq!(unsealed, [0x71; 32]);
    assert_eq!(first.decrypt_easy_in_place(AAD, &mut last).unwrap(), [0; 4]);
}

#[test]
fn only_generated_nonces_of_a_transport_key_count() {
    let transport = transport();
    transport
        .encrypt(&[1; 12][..], AAD, b"chosen nonce")
        .unwrap();
    // Storage without room for a nonce and tag never reaches the count.
    assert!(matches!(
        transport.encrypt_easy_in_place(AAD, &mut [0; 27]),
        Err(Error::NotEnoughData)
    ));
    assert_eq!(sealed(&transport), 0);
    transport.encrypt_easy(AAD, b"one").unwrap();
    assert_eq!(sealed(&transport), 1);
    let other = SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key([0x36; 32]).unwrap();
    assert!(other.seals.is_none());
}
