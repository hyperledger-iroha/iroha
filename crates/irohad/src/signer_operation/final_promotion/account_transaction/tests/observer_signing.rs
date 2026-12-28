//! Observer transactions retain actual native challenges, scoped fees and exact signature bytes.
use super::*;

#[test]
fn observer_factory_from_account_workflow_retains_exact_payload_and_native_floor() {
    let mut f = Fixture::new();
    let receipt = f.receipt_check(None);
    let prepared = f.prepare(receipt);
    let observer = prepared
        .observer_transactions(
            key(3).public_key().clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .unwrap();
    let check = f.begin_account_check(&prepared);
    let instruction = check.instruction().clone();
    let FinalPromotionAccountCustodyActionV1::Check(expected) = &instruction.action else {
        panic!("account Check");
    };
    let payload = f.observer_payload(instruction.clone().into());
    let exact = payload.clone();
    let mut calls = 0;
    let pending = observer
        .sign_account_with(check, payload, |request| {
            calls += 1;
            assert_eq!(request.payload(), &exact);
            assert_eq!(
                request.signing_message(),
                TransactionBuilder::from_payload(exact.clone())
                    .unwrap()
                    .payload_hash_bytes()
            );
            Signature::try_new(key(3).private_key(), request.signing_message())
                .map_err(|_| ObserverError::Provider)
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(pending.signed_transaction().payload(), &exact);
    assert_eq!(
        f.native
            .commit(NOW, vec![pending.signed_transaction().clone()]),
        [true]
    );
    let verified = pending.verify_finalized(|| Ok(times().1)).unwrap();
    assert_eq!(verified.instruction(), &instruction);
    assert_eq!(verified.original_floor().height, expected.minimum_height);
    assert_eq!(
        verified.original_floor().block_hash,
        expected.minimum_block_hash
    );
    prepared.authorize(verified, times().0, times().1).unwrap();
}

#[test]
fn observer_rejects_instruction_purpose_authority_and_fee_substitution_before_key_io() {
    let mut f = Fixture::new();
    let receipt = f.receipt_check(None);
    let account_prepared = f.prepare(receipt);
    let foreign_purpose = f
        .begin_account_check(&account_prepared)
        .instruction()
        .clone();
    let observer = f.observer_transactions();
    let floor = f.native.finalized_floor();
    for mutation in 0..7 {
        let prepared = f.prepare_receipt_check(None, Duration::from_secs(60));
        let original = prepared.instruction().clone();
        let mut payload = f.observer_payload(original.clone().into());
        match mutation {
            0 => payload.authority = account(2),
            1 => payload.domain = TransactionDomain::Genesis,
            2 => {
                let mut substituted = original.clone();
                let FinalPromotionAuthorityActionV1::Check(check) = &mut substituted.action else {
                    panic!("Check");
                };
                check.challenge = [0xFE; 32];
                payload.instructions = Executable::Instructions(vec![substituted.into()].into());
            }
            3 => {
                payload.instructions =
                    Executable::Instructions(vec![foreign_purpose.clone().into()].into())
            }
            4 => {
                payload.instructions = Executable::Instructions(
                    vec![original.clone().into(), original.clone().into()].into(),
                )
            }
            5 => payload.instructions = account_prepared.payload.instructions.clone(),
            6 => {
                payload = TransactionBuilder::new(
                    *f.native.state().network_id_ref(),
                    account(3),
                    FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(1)),
                )
                .with_instructions([original])
                .into_payload()
                .unwrap()
            }
            _ => unreachable!(),
        }
        let rejected = observer.sign_receipt_with(prepared, payload, |_| {
            panic!("payload rejection must precede observer key I/O")
        });
        assert!(
            matches!(rejected, Err(ObserverError::Payload)),
            "mutation {mutation}"
        );
        assert_eq!(f.native.finalized_floor(), floor);
    }
    let prepared = f.begin_account_check(&account_prepared);
    let receipt = f.prepare_receipt_check(None, Duration::from_secs(60));
    let payload = f.observer_payload(receipt.instruction().clone().into());
    assert!(matches!(
        observer.sign_account_with(prepared, payload, |_| panic!(
            "cross-purpose Check cannot reach signer"
        )),
        Err(ObserverError::Payload)
    ));
}

#[test]
fn observer_rejects_protected_keys_provider_substitution_and_wrong_message() {
    let f = Fixture::new();
    let multisig = AccountId::new_multisig(
        iroha_data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha_data_model::account::MultisigMember::new(key(3).public_key().clone(), 1)
                    .unwrap(),
            ],
        )
        .unwrap(),
    );
    let secp256k1_key =
        iroha_crypto::KeyPair::try_from_seed(vec![3; 32], iroha_crypto::Algorithm::Secp256k1)
            .unwrap()
            .public_key()
            .clone();
    let secp256k1 = AccountId::new(secp256k1_key.clone());
    // Each observer is offered the key that binds it (a member key for the multisig), so each
    // refusal is the protected-key, class or algorithm rule rather than the key binding.
    for (observer, observer_key) in [
        (account(2), key(2).public_key().clone()),
        (account(4), key(4).public_key().clone()),
        (multisig, key(3).public_key().clone()),
        (secp256k1, secp256k1_key),
    ] {
        assert!(matches!(
            FinalPromotionObserverTransactionsV1::new(
                f.receipt_policy.binding.clone(),
                f.account_policy.binding.clone(),
                observer,
                observer_key,
                FeePaymentIntent::authority(Vec::new(), None),
            ),
            Err(ObserverError::Binding)
        ));
    }
    let mut wrong_deployment = f.account_policy.binding.clone();
    wrong_deployment.purpose = SignerPurposeBindingV1::FinalPromotionAccountTransaction {
        deployment_id: "promotion-secondary".into(),
    };
    assert!(matches!(
        FinalPromotionObserverTransactionsV1::new(
            f.receipt_policy.binding.clone(),
            wrong_deployment,
            account(3),
            key(3).public_key().clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        ),
        Err(ObserverError::Binding)
    ));
    let observer = f.observer_transactions();
    for (signer, wrong_message) in [(2, false), (4, false), (9, false), (3, true)] {
        let prepared = f.prepare_receipt_check(None, Duration::from_secs(60));
        let payload = f.observer_payload(prepared.instruction().clone().into());
        let mut calls = 0;
        let result = observer.sign_receipt_with(prepared, payload, |request| {
            calls += 1;
            let message = if wrong_message {
                b"another observer transaction"
            } else {
                request.signing_message()
            };
            Signature::try_new(key(signer).private_key(), message)
                .map_err(|_| ObserverError::Provider)
        });
        assert_eq!(calls, 1);
        assert!(matches!(result, Err(ObserverError::Provider)));
    }
}

#[test]
fn observer_requires_complete_account_binding_before_key_io_with_unchanged_public_target() {
    let mut f = Fixture::new();
    let receipt = f.receipt_check(None);
    let account_prepared = f.prepare(receipt);
    let observer = f.observer_transactions();
    let original = f.begin_account_check(&account_prepared);
    assert_eq!(original.binding(), &f.account_policy.binding);
    let instruction = original.instruction().clone();
    let (height, block_hash, context_id) = f.native.finalized_floor();
    for mutation in 0..8 {
        let mut binding = f.account_policy.binding.clone();
        match mutation {
            0 => binding.runtime_handle.push_str("-alternate"),
            1 => binding.key_handle.push_str("-alternate"),
            2 => binding.key_revision += 1,
            3 => binding.policy_revision += 1,
            4 => binding.policy_digest = [0xAD; 32],
            5 => binding.chain_id = "alternate-production-chain".into(),
            6 => binding.service_id.push_str("-alternate"),
            7 => binding.administrator_id.push_str("-alternate"),
            _ => unreachable!(),
        }
        binding.validate().unwrap();
        assert_eq!(binding.network_id, f.account_policy.binding.network_id);
        assert_eq!(binding.purpose, f.account_policy.binding.purpose);
        assert_eq!(binding.public_key, f.account_policy.binding.public_key);
        let prepared = begin_final_promotion_account_check_v1(
            Arc::clone(f.native.state()),
            FinalPromotionAccountCheckExpectedV1 {
                binding: binding.clone(),
                observer: account(3),
                expected_account: account(2),
                transaction_payload_digest: account_prepared.payload_digest(),
                control_revision: instruction.expected_control_revision,
                control_digest: instruction.expected_control_digest,
                floor: FinalPromotionAccountCheckFloorV1 {
                    height,
                    block_hash,
                    context_id,
                },
            },
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(prepared.binding(), &binding);
        let payload = f.observer_payload(prepared.instruction().clone().into());
        assert!(
            matches!(
                observer.sign_account_with(prepared, payload, |_| {
                    panic!("complete binding mismatch must precede observer key I/O")
                }),
                Err(ObserverError::Binding)
            ),
            "mutation {mutation}"
        );
    }
}

#[test]
fn observer_expiry_during_key_io_does_not_renew_original_challenge() {
    let f = Fixture::new();
    let observer = f.observer_transactions();
    let prepared = f.prepare_receipt_check(None, Duration::from_secs(1));
    let payload = f.observer_payload(prepared.instruction().clone().into());
    let floor = f.native.finalized_floor();
    let mut calls = 0;
    let result = observer.sign_receipt_with(prepared, payload, |request| {
        calls += 1;
        std::thread::sleep(Duration::from_millis(1_100));
        Signature::try_new(key(3).private_key(), request.signing_message())
            .map_err(|_| ObserverError::Provider)
    });
    assert_eq!(calls, 1);
    assert!(matches!(result, Err(ObserverError::Check)));
    assert_eq!(f.native.finalized_floor(), floor);
}

#[test]
fn observer_binding_refusal_retries_original_pool_signed_payload_and_deadline_once() {
    use iroha_core::query::final_promotion_authority::observation::NativeCheckBindingErrorV1;

    // The same pool funds retired State generations. Pin before creating the
    // fixture so refunds cannot change the baseline during the binding check.
    let _retirement = crossbeam_epoch::pin();
    let f = Fixture::new();
    let observer = f.observer_transactions();
    let prepared = f.prepare_receipt_check(None, Duration::from_secs(60));
    let deadline = prepared.deadline();
    let instruction = prepared.instruction().clone();
    let payload = f.observer_payload(instruction.clone().into());
    let expected = payload.clone();
    let pool = f.native.state().ivm_execution_budget();
    let limit = pool.limit_bytes();
    let baseline = pool.reserved_bytes();
    let mut signer_calls = 0;
    let mut original_signature = None;
    let mut waits = 0;
    let pending = observer
        .sign_receipt_waiting(
            prepared,
            payload,
            |request| {
                signer_calls += 1;
                assert_eq!(request.payload(), &expected);
                let signature = Signature::try_new(key(3).private_key(), request.signing_message())
                    .map_err(|_| ObserverError::Provider)?;
                original_signature = Some(signature.clone());
                pool.set_limit_bytes(0);
                Ok(signature)
            },
            |failure, delay| {
                waits += 1;
                assert_eq!(failure.deadline(), deadline);
                assert!(failure.error().is_retryable());
                let NativeCheckBindingErrorV1::Deferred(original) = failure.error() else {
                    panic!("original State frame admission")
                };
                assert!(matches!(
                    original.allocation_refusal(),
                    Some(iroha_allocation::AllocationRefusal::ExceedsLimit { limit_bytes: 0, .. })
                ));
                assert_eq!(pool.reserved_bytes(), baseline);
                assert_eq!(delay, Duration::from_millis(1));
                pool.set_limit_bytes(limit);
            },
        )
        .unwrap();
    assert_eq!(signer_calls, 1);
    assert_eq!(waits, 1);
    assert_eq!(pending.deadline(), deadline);
    assert_eq!(pending.signed_transaction().payload(), &expected);
    pending.signed_transaction().verify_signature().unwrap();
    let exact = TransactionBuilder::from_payload(expected)
        .unwrap()
        .try_build_with_signature(original_signature.unwrap(), key(3).public_key())
        .unwrap();
    assert_eq!(pending.signed_transaction(), &exact);
    assert!(pool.reserved_bytes() > baseline);
    drop(pending);
    assert_eq!(pool.reserved_bytes(), baseline);
}

#[test]
fn observer_binding_capacity_expiry_is_local_unavailability_without_resigning() {
    // The same pool funds retired State generations. Pin before creating the
    // fixture so refunds cannot change the baseline during the binding check.
    let _retirement = crossbeam_epoch::pin();
    let f = Fixture::new();
    let observer = f.observer_transactions();
    // The lifetime must cover payload preparation and the one signature on a loaded
    // machine; the refused binding's wait below still crosses exactly this deadline.
    let prepared = f.prepare_receipt_check(None, Duration::from_secs(5));
    let deadline = prepared.deadline();
    let payload = f.observer_payload(prepared.instruction().clone().into());
    let pool = f.native.state().ivm_execution_budget();
    let limit = pool.limit_bytes();
    let baseline = pool.reserved_bytes();
    let mut signer_calls = 0;
    let mut waits = 0;
    let mut before_retry = None;
    let result = observer.sign_receipt_waiting(
        prepared,
        payload,
        |request| {
            signer_calls += 1;
            let signature = Signature::try_new(key(3).private_key(), request.signing_message())
                .map_err(|_| ObserverError::Provider)?;
            pool.set_limit_bytes(0);
            Ok(signature)
        },
        |failure, _| {
            waits += 1;
            assert_eq!(failure.deadline(), deadline);
            assert!(failure.error().is_retryable());
            // The refused binding released its whole attempt before the service delay.
            assert_eq!(pool.reserved_bytes(), baseline);
            // Service delay crosses exactly the existing deadline; no replacement lifetime.
            std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
            // The expired retry must leave the original pool balance untouched.
            assert_eq!(pool.reserved_bytes(), baseline);
            before_retry = Some(pool.reserved_bytes());
        },
    );
    pool.set_limit_bytes(limit);
    assert!(matches!(result, Err(ObserverError::Unavailable)));
    assert_eq!(signer_calls, 1);
    assert_eq!(waits, 1);
    assert_eq!(Some(pool.reserved_bytes()), before_retry);
}

#[test]
fn observer_key_that_does_not_bind_the_observer_is_refused_at_new_without_a_provider_call() {
    let f = Fixture::new();
    let secp256k1 =
        iroha_crypto::KeyPair::try_from_seed(vec![3; 32], iroha_crypto::Algorithm::Secp256k1)
            .unwrap()
            .public_key()
            .clone();
    // An unrelated key, both protected custody keys, and a key from the same seed under another
    // algorithm: none is the observer's key, so none binds `account(3)`.
    for forged in [
        key(9).public_key().clone(),
        key(2).public_key().clone(),
        key(4).public_key().clone(),
        secp256k1,
    ] {
        let prepared = f.prepare_receipt_check(None, Duration::from_secs(60));
        let payload = f.observer_payload(prepared.instruction().clone().into());
        let mut calls = 0;
        let result = FinalPromotionObserverTransactionsV1::new(
            f.receipt_policy.binding.clone(),
            f.account_policy.binding.clone(),
            account(3),
            forged,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .and_then(|observer| {
            observer
                .sign_receipt_with(prepared, payload, |request| {
                    calls += 1;
                    Signature::try_new(key(3).private_key(), request.signing_message())
                        .map_err(|_| ObserverError::Provider)
                })
                .map(drop)
        });
        assert!(matches!(result, Err(ObserverError::Binding)));
        assert_eq!(calls, 0);
    }
    // The account workflow's factory passes the key through to the same binding for the
    // retained observer: a forged key is a binding failure, before any provider is reached.
    let mut f = f;
    let receipt = f.receipt_check(None);
    let prepared = f.prepare(receipt);
    for forged in [key(9), key(2), key(4)] {
        assert!(matches!(
            prepared.observer_transactions(
                forged.public_key().clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            ),
            Err(Error::Binding)
        ));
    }
    prepared
        .observer_transactions(
            key(3).public_key().clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .unwrap();
}
