//! Original-account components, not an installed producer or phone qualification.

use iroha_crypto::KeyPair;

use super::*;

#[test]
fn intake_requires_same_qualified_scheme_manifest_and_provider() {
    let installation = ([1; 32], [2; 32]);
    require_installation(installation, installation, installation.0).unwrap();
    for field in 0..3 {
        let mut qualified = installation;
        let mut provider = installation.0;
        match field {
            0 => qualified.0[0] ^= 1,
            1 => qualified.1[0] ^= 1,
            _ => provider[0] ^= 1,
        }
        assert!(require_installation(installation, qualified, provider).is_err());
    }
}

#[test]
fn asset_original_binds_native_review_scale_and_exact_monetary_scope() {
    use iroha_crypto::Hash;
    use iroha_data_model::{asset::AssetDefinitionId, nexus::AxtAssetIncarnationV1};
    let scope = KagemushaWalletAssetScopeV1::new(
        AssetDefinitionId::from_uuid_bytes([
            0x2f, 0x17, 0xc7, 0x24, 0x66, 0xf8, 0x4a, 0x4b, 0xb8, 0xa8, 0xe2, 0x48, 0x84, 0xfd,
            0xcd, 0x2f,
        ])
        .unwrap(),
        &AxtAssetIncarnationV1::try_from_bytes(
            *Hash::new(b"intake component asset incarnation").as_ref(),
        )
        .unwrap(),
        2,
    )
    .unwrap();
    let original = norito::encode_canonical(&scope).unwrap();
    assert_eq!(
        asset_scope(&original, &scope.asset_digest()).unwrap(),
        scope
    );
    for changed in [
        KagemushaWalletAssetScopeV1 {
            scale: 3,
            ..scope.clone()
        },
        KagemushaWalletAssetScopeV1 {
            asset_incarnation: *Hash::new(b"other intake component incarnation").as_ref(),
            ..scope.clone()
        },
    ] {
        let changed_original = norito::encode_canonical(&changed).unwrap();
        assert!(asset_scope(&changed_original, &scope.asset_digest()).is_err());
    }
    let mut trailing = original.clone();
    trailing.push(0);
    assert!(asset_scope(&trailing, &scope.asset_digest()).is_err());
    assert!(asset_scope(&[], &scope.asset_digest()).is_err());
    assert!(
        asset_scope(
            &vec![0; ASSET_SCOPE_ORIGINAL_MAX_BYTES_V1 + 1],
            &scope.asset_digest()
        )
        .is_err()
    );
    assert!(asset_scope(&original, &[0; 32]).is_err());
}

fn existing_account(seed: u8, algorithm: Algorithm) -> (KeyPair, AccountId, Vec<u8>) {
    let key = KeyPair::from_seed(vec![seed; 32], algorithm);
    let owner = AccountId::new(key.public_key().clone());
    let original = norito::encode_canonical(&owner).unwrap();
    (key, owner, original)
}

/// The 32 raw bytes of an Ed25519 key pair's public key, as a native export carries them.
fn key_bytes(key: &KeyPair) -> [u8; 32] {
    key.public_key().to_bytes().1.try_into().unwrap()
}

fn multisig_account(seeds: &[u8]) -> AccountId {
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};
    let members = seeds
        .iter()
        .map(|seed| {
            let key = KeyPair::from_seed(vec![*seed; 32], Algorithm::Ed25519);
            MultisigMember::new(key.public_key().clone(), 1).unwrap()
        })
        .collect();
    AccountId::new_multisig(MultisigPolicy::new(1, members).unwrap())
}

/// The section 6.5 checks run in their order: class, clear curve, canonical Ed25519 key,
/// binding. Each refusal below also fails every later check, so the reported step pins the
/// order, and a forged key (valid Ed25519, another account's) is refused by the binding.
#[test]
fn account_key_checks_run_in_the_section_6_5_order() {
    let (key, owner, _) = existing_account(3, Algorithm::Ed25519);
    let (forged, _, _) = existing_account(5, Algorithm::Ed25519);
    let (secp_key, secp, _) = existing_account(9, Algorithm::Secp256k1);
    let multisig = multisig_account(&[3]);
    // Not canonical Ed25519: the identity point, small order.
    let mut small_order = [0; 32];
    small_order[0] = 1;
    // A multisig account is refused by its class, even with a member's key.
    assert_eq!(
        bind_account_key_bytes(&multisig, &key_bytes(&key)).unwrap_err(),
        AccountKeyRefusalV1::Class
    );
    assert_eq!(
        bind_account_public_key(&multisig, key.public_key()).unwrap_err(),
        AccountKeyRefusalV1::Class
    );
    // A single-key account of another curve is refused by its curve before any key is read.
    assert_eq!(
        bind_account_key_bytes(&secp, &small_order).unwrap_err(),
        AccountKeyRefusalV1::Curve
    );
    assert_eq!(
        bind_account_public_key(&secp, secp_key.public_key()).unwrap_err(),
        AccountKeyRefusalV1::Curve
    );
    // An Ed25519 account: a key that is not canonical Ed25519, then a forged key.
    assert_eq!(
        bind_account_key_bytes(&owner, &small_order).unwrap_err(),
        AccountKeyRefusalV1::Key
    );
    assert_eq!(
        bind_account_public_key(&owner, secp_key.public_key()).unwrap_err(),
        AccountKeyRefusalV1::Key
    );
    assert_eq!(
        bind_account_key_bytes(&owner, &key_bytes(&forged)).unwrap_err(),
        AccountKeyRefusalV1::Binding
    );
    assert_eq!(
        bind_account_public_key(&owner, forged.public_key()).unwrap_err(),
        AccountKeyRefusalV1::Binding
    );
    // The account's own key is admitted by both forms.
    assert_eq!(
        bind_account_key_bytes(&owner, &key_bytes(&key)).unwrap(),
        *key.public_key()
    );
    assert!(core::ptr::eq(
        bind_account_public_key(&owner, key.public_key()).unwrap(),
        key.public_key()
    ));
}

/// Authorization refuses a forged key, and a key other than the retained one, with the
/// existing error and before any signature is read; the retained key alone is not trusted.
#[test]
fn account_authorization_refuses_forged_and_unretained_keys_before_the_signature() {
    let (key, owner, _) = existing_account(13, Algorithm::Ed25519);
    let (forged, _, _) = existing_account(15, Algorithm::Ed25519);
    let message = [17; 32];
    let signature = Signature::try_new(key.private_key(), &message).unwrap();
    let forged_signature = Signature::try_new(forged.private_key(), &message).unwrap();
    authorize_account(
        &owner,
        key.public_key(),
        &key_bytes(&key),
        &message,
        signature.payload(),
    )
    .unwrap();
    let refused = |retained: &KeyPair, supplied: &KeyPair, signature: &[u8]| {
        authorize_account(
            &owner,
            retained.public_key(),
            &key_bytes(supplied),
            &message,
            signature,
        )
    };
    for (retained, supplied, signature) in [
        // The forged key signs, but does not bind the account.
        (&forged, &forged, forged_signature.payload()),
        (&key, &forged, forged_signature.payload()),
        // The account's key, but not the one begin retained (a retained key that does
        // not bind cannot come from begin; it is still not trusted alone).
        (&forged, &key, signature.payload()),
    ] {
        assert!(matches!(
            refused(retained, supplied, signature),
            Err(Error::Authority("existing single Ed25519 account"))
        ));
    }
    // A malformed signature is reported only after the key: the key error wins.
    assert!(matches!(
        refused(&key, &forged, &[]),
        Err(Error::Authority("existing single Ed25519 account"))
    ));
    assert!(matches!(
        refused(&key, &key, &[]),
        Err(Error::Authority("original account authorization bound"))
    ));
    // A non-canonical key is refused as a key, not as a signature.
    let mut small_order = [0; 32];
    small_order[0] = 1;
    assert!(matches!(
        authorize_account(
            &owner,
            key.public_key(),
            &small_order,
            &message,
            signature.payload()
        ),
        Err(Error::Authority("existing single Ed25519 account"))
    ));
}

#[test]
fn account_original_must_be_exact_existing_ed25519_owner() {
    let (_, owner, original) = existing_account(7, Algorithm::Ed25519);
    let digest = kagemusha_wallet_account_digest_v1(&owner).unwrap();
    assert_eq!(account(&original, &digest).unwrap(), owner);
    let (_, other, foreign) = existing_account(11, Algorithm::Ed25519);
    assert_ne!(kagemusha_wallet_account_digest_v1(&other).unwrap(), digest);
    assert!(account(&foreign, &digest).is_err());
    assert!(account(&original, &[0; 32]).is_err());
    let mut trailing = original.clone();
    trailing.push(0);
    assert!(account(&trailing, &digest).is_err());
    assert!(account(&[], &digest).is_err());
    assert!(account(&vec![0; ACCOUNT_ORIGINAL_MAX_BYTES_V1 + 1], &digest).is_err());
    let (_, secp, secp_original) = existing_account(13, Algorithm::Secp256k1);
    assert!(
        account(
            &secp_original,
            &kagemusha_wallet_account_digest_v1(&secp).unwrap()
        )
        .is_err()
    );
}

#[test]
fn native_open_authorization_binds_every_exact_original_and_source_role() {
    let (key, owner, account_original) = existing_account(17, Algorithm::Ed25519);
    let nonce = [19; 32];
    let manifest = [23; 32];
    let slot = KagemushaWalletSlotIdV1([29; 32]);
    let marker = [31; 32];
    let credential = [1, 2, 3];
    let certificate = [4, 5];
    let message = open_message(
        &nonce,
        &manifest,
        &slot,
        &marker,
        [&credential, &certificate, &account_original, &[7, 8]],
    );
    let signature = Signature::try_new(key.private_key(), &message).unwrap();
    let retained = key.public_key();
    let key_bytes = key_bytes(&key);
    authorize_account(&owner, retained, &key_bytes, &message, signature.payload()).unwrap();
    for changed in [
        open_message(
            &nonce,
            &manifest,
            &slot,
            &marker,
            [&credential, &certificate, &account_original, &[7, 9]],
        ),
        open_message(
            &[37; 32],
            &manifest,
            &slot,
            &marker,
            [&credential, &certificate, &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &[41; 32],
            &slot,
            &marker,
            [&credential, &certificate, &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &manifest,
            &KagemushaWalletSlotIdV1([43; 32]),
            &marker,
            [&credential, &certificate, &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &manifest,
            &slot,
            &[47; 32],
            [&credential, &certificate, &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &manifest,
            &slot,
            &marker,
            [&[1, 2, 4], &certificate, &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &manifest,
            &slot,
            &marker,
            [&credential, &[4, 6], &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &manifest,
            &slot,
            &marker,
            [&certificate, &credential, &account_original, &[7, 8]],
        ),
        open_message(
            &nonce,
            &manifest,
            &slot,
            &marker,
            [&credential[..2], &[3, 4, 5], &account_original, &[7, 8]],
        ),
    ] {
        assert_ne!(changed, message);
        assert!(
            authorize_account(&owner, retained, &key_bytes, &changed, signature.payload()).is_err()
        );
    }
    let (_, other, foreign_original) = existing_account(53, Algorithm::Ed25519);
    let other_message = open_message(
        &nonce,
        &manifest,
        &slot,
        &marker,
        [&credential, &certificate, &foreign_original, &[7, 8]],
    );
    assert_ne!(other_message, message);
    assert!(
        authorize_account(&other, retained, &key_bytes, &message, signature.payload()).is_err()
    );
    assert!(
        authorize_account(
            &owner,
            retained,
            &key_bytes,
            &other_message,
            signature.payload()
        )
        .is_err()
    );
}

#[test]
fn account_authorization_rejects_wrong_length_mutations_and_non_ed_owner() {
    let (key, owner, _) = existing_account(59, Algorithm::Ed25519);
    let message = [61; 32];
    let signature = Signature::try_new(key.private_key(), &message).unwrap();
    assert_eq!(signature.payload().len(), 64);
    let retained = key.public_key();
    let bytes = key_bytes(&key);
    let check = |account: &AccountId, message: &[u8], signature: &[u8]| {
        authorize_account(account, retained, &bytes, message, signature)
    };
    check(&owner, &message, signature.payload()).unwrap();
    assert!(check(&owner, &message, &signature.payload()[..63]).is_err());
    let mut trailing = signature.payload().to_vec();
    trailing.push(0);
    assert!(check(&owner, &message, &trailing).is_err());
    assert!(check(&owner, &message[..31], signature.payload()).is_err());
    let mut changed = signature.payload().to_vec();
    changed[0] ^= 1;
    assert!(check(&owner, &message, &changed).is_err());
    let (_, secp, _) = existing_account(67, Algorithm::Secp256k1);
    assert!(matches!(
        check(&secp, &message, signature.payload()),
        Err(Error::Authority("existing single Ed25519 account"))
    ));
}

#[test]
fn refused_check_retains_same_move_only_allocation_and_reconciled_data() {
    // DATA exercises the SAME private move-only check boundary used by genuine begin
    // and finish. It does not construct an installation, provider, Pending or admission.
    let mut owner = Box::new((vec![1, 2, 3], 0usize));
    let address = std::ptr::from_ref(owner.as_ref());
    for expected in 1..=3 {
        let refused = retain_checked(owner, |data| {
            data.1 += 1; // Genuine checks may reconcile custody before later refusal.
            Err::<(), _>(Error::SourceChanged)
        });
        let Err((returned, Error::SourceChanged)) = refused else {
            panic!("custody must return");
        };
        owner = returned;
        assert_eq!(std::ptr::from_ref(owner.as_ref()), address);
        assert_eq!(owner.0, [1, 2, 3]);
        assert_eq!(owner.1, expected);
    }
    let Ok((owner, original)) = retain_checked(owner, |data| Ok(data.0.clone())) else {
        panic!("successful check must return custody too");
    };
    assert_eq!(std::ptr::from_ref(owner.as_ref()), address);
    assert_eq!(original, [1, 2, 3]);
}

#[test]
fn account_refusal_and_retry_reuse_exact_original_challenge() {
    let (key, account, account_original) = existing_account(71, Algorithm::Ed25519);
    let challenge = open_message(
        &[73; 32],
        &[79; 32],
        &KagemushaWalletSlotIdV1([83; 32]),
        &[89; 32],
        [&[1, 2], &[3, 4], &account_original, &[5, 6]],
    );
    let signature = Signature::try_new(key.private_key(), &challenge).unwrap();
    let retained = key.public_key();
    let bytes = key_bytes(&key);
    let owner = Box::new((account, challenge.clone()));
    let address = std::ptr::from_ref(owner.as_ref());
    let Err((owner, Error::Authority(_))) = retain_checked(owner, |data| {
        authorize_account(
            &data.0,
            retained,
            &bytes,
            &data.1,
            &signature.payload()[..63],
        )
    }) else {
        panic!("invalid original signature must retain owner");
    };
    assert_eq!(std::ptr::from_ref(owner.as_ref()), address);
    assert_eq!(owner.1, challenge);
    // A forged key is refused with the same owner retained.
    let (forged, _, _) = existing_account(72, Algorithm::Ed25519);
    let Err((owner, Error::Authority("existing single Ed25519 account"))) =
        retain_checked(owner, |data| {
            authorize_account(
                &data.0,
                retained,
                &key_bytes(&forged),
                &data.1,
                signature.payload(),
            )
        })
    else {
        panic!("forged account key must retain owner");
    };
    assert_eq!(std::ptr::from_ref(owner.as_ref()), address);
    let Ok((owner, ())) = retain_checked(owner, |data| {
        authorize_account(&data.0, retained, &bytes, &data.1, signature.payload())
    }) else {
        panic!("same original challenge/signature must verify");
    };
    assert_eq!(std::ptr::from_ref(owner.as_ref()), address);
    assert_eq!(owner.1, challenge);
}

#[test]
fn original_retry_carrier_is_bounded_exact_and_role_separated() {
    let original: [&[u8]; 4] = [&[1, 2], &[3], &[4, 5], &[6]];
    let retained = retain_originals(original).unwrap();
    assert!(same_originals(&retained, original));
    // Same concatenation never permits role repartitioning or replacement DATA.
    assert!(!same_originals(&retained, [&[1], &[2, 3], &[4, 5], &[6]]));
    assert!(!same_originals(
        &retained,
        [&[1, 2], &[3], &[4, 5], &[6, 0]]
    ));
    let bounds = [
        KAGEMUSHA_WALLET_CREDENTIAL_MAX_BYTES_V1,
        KAGEMUSHA_WALLET_MESSAGE_MAX_BYTES_V1,
        ACCOUNT_ORIGINAL_MAX_BYTES_V1,
        ASSET_SCOPE_ORIGINAL_MAX_BYTES_V1,
    ];
    for (index, bound) in bounds.into_iter().enumerate() {
        let excessive = vec![1; bound + 1];
        let mut proposed = original;
        proposed[index] = &excessive;
        assert!(retain_originals(proposed).is_none());
        let exact = vec![1; bound];
        proposed[index] = &exact;
        assert!(retain_originals(proposed).is_some());
    }
    // Empty malformed DATA may be retained boundedly; authenticating it still refuses.
    assert!(retain_originals([&[]; 4]).is_some());
}

#[test]
fn refused_late_begin_never_reselects_the_validated_source() {
    let original = (KagemushaWalletSlotIdV1([97; 32]), [101; 32]);
    let mut retained = None;
    pin_selected_source(&mut retained, original).unwrap();
    pin_selected_source(&mut retained, original).unwrap();
    for changed in [
        (KagemushaWalletSlotIdV1([103; 32]), original.1),
        (original.0, [107; 32]),
    ] {
        assert!(matches!(
            pin_selected_source(&mut retained, changed),
            Err(Error::SourceChanged)
        ));
        assert_eq!(retained, Some(original));
    }
}

#[test]
fn canonical_account_and_asset_reads_keep_original_refusal_and_exact_retry() {
    let (_, account_value, original) = existing_account(93, Algorithm::Ed25519);
    let digest = kagemusha_wallet_account_digest_v1(&account_value).unwrap();
    let all: norito::json::Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/kagemusha/wallet_v1_vectors.json"
    )))
    .unwrap();
    let row = all["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["type"].as_str() == Some("KagemushaWalletAssetScopeV1"))
        .unwrap();
    let scope: KagemushaWalletAssetScopeV1 =
        norito::decode_canonical(&hex::decode(row["canonical_hex"].as_str().unwrap()).unwrap())
            .unwrap();
    let scope_original = norito::encode_canonical(&scope).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 64);
    let account_error =
        norito::with_decode_limits_scope(limits, || account(&original, &digest)).unwrap_err();
    let asset_error = norito::with_decode_limits_scope(limits, || {
        asset_scope(&scope_original, &scope.asset_digest())
    })
    .unwrap_err();
    for error in [account_error, asset_error] {
        let Error::DecodeResource(ref cause) = error else {
            panic!("original local read required")
        };
        assert_eq!(
            cause.kind(),
            norito::core::DecodeLocalRefusalKind::EnclosingLimit
        );
        let cloned = error.clone();
        let Error::DecodeResource(copy) = cloned else {
            unreachable!()
        };
        assert_eq!(cause, &copy);
        let mapped =
            error.into_state_error(crate::kagemusha_wallet_state_v1::Error::Proof("unused"));
        assert!(matches!(
            mapped,
            crate::kagemusha_wallet_state_v1::Error::DecodeResource(_)
        ));
        // Retaining the real owner must not manufacture a fresh attempt under another scope.
        let replay = norito::with_decode_limits_scope(limits, || {
            norito::core::classify_decode_attempt::<()>(|| Err(copy.into_error()))
        })
        .unwrap_err();
        assert_eq!(replay.kind(), norito::core::DecodeAttemptErrorKind::Invalid);
    }
    assert_eq!(account(&original, &digest).unwrap(), account_value);
    assert_eq!(
        asset_scope(&scope_original, &scope.asset_digest()).unwrap(),
        scope
    );
    assert!(matches!(
        account(&[0], &digest),
        Err(Error::Authority("canonical account frame"))
    ));
    assert!(matches!(
        asset_scope(&[0], &scope.asset_digest()),
        Err(Error::Authority("canonical asset scope original"))
    ));
    assert!(matches!(
        account(&original, &[0; 32]),
        Err(Error::Authority("enrolled account"))
    ));
}

#[test]
fn refused_actual_account_read_retains_same_move_only_intake_allocation() {
    let (_, value, bytes) = existing_account(94, Algorithm::Ed25519);
    let digest = kagemusha_wallet_account_digest_v1(&value).unwrap();
    let retained = Box::new(bytes);
    let identity = core::ptr::from_ref(&*retained);
    let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 64);
    let (retained, error) = norito::with_decode_limits_scope(limits, || {
        retain_checked(retained, |original| account(original, &digest))
    })
    .expect_err("real decoder refusal");
    assert!(matches!(error, Error::DecodeResource(_)));
    assert_eq!(core::ptr::from_ref(&*retained), identity);
    let (retained, decoded) =
        retain_checked(retained, |original| account(original, &digest)).unwrap();
    assert_eq!(core::ptr::from_ref(&*retained), identity);
    assert_eq!(decoded, value);
}

#[test]
fn nested_preparation_refusals_keep_original_owner_and_semantic_fallbacks() {
    use crate::kagemusha_wallet_proofs_v1::Error as ProofError;
    use crate::kagemusha_wallet_state_v1::Error as StateError;
    let bytes = norito::encode_canonical(&vec![7u8; 128]).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    let captured = norito::with_decode_limits_scope(limits, || {
        norito::decode_canonical_for_admission::<Vec<u8>>(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
    })
    .unwrap_err()
    .into_local_refusal()
    .unwrap();
    let expected = captured.clone();
    let proof = ProofError::preparation_read(StateError::DecodeResource(captured));
    let intake = Error::preparation(proof, "installed preparation source");
    let StateError::DecodeResource(retained) = intake.into_state_error(StateError::Proof("unused"))
    else {
        panic!("lost original refusal")
    };
    assert_eq!(retained, expected);
    let intake = Error::operation(
        StateError::DecodeResource(retained),
        "issuer-authenticated originals",
    );
    assert!(matches!(intake, Error::DecodeResource(original) if original == expected));
    assert!(matches!(
        ProofError::preparation_read(StateError::Invalid("bad original")),
        ProofError::Authority
    ));
    assert!(matches!(
        Error::preparation(ProofError::Authority, "installed preparation source"),
        Error::Authority("installed preparation source")
    ));
    assert!(matches!(
        Error::operation(
            StateError::Invalid("bad original"),
            "issuer-authenticated originals"
        ),
        Error::Authority("issuer-authenticated originals")
    ));
    assert!(matches!(
        Error::Authority("bad account")
            .into_state_error(StateError::Invalid("review destination account original")),
        StateError::Invalid("review destination account original")
    ));
}

#[path = "tests/credential_source.rs"]
mod credential_source;
