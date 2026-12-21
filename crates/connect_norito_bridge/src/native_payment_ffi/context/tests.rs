//! Original session/fee/trust binding controls using genuine fixture genesis.
use super::*;
use iroha_crypto::Algorithm;
use iroha_data_model::{
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettlementId,
    },
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::{FeeChargeKind, FeeChargeLimit},
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;
use std::num::NonZeroU64;

fn signer() -> KeyPair {
    KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519)
}
fn pins(native: &NativeFinalityFixture) -> Vec<u8> {
    let verifier = native.verifier();
    let epoch = verifier.initial_epoch();
    let roster: Vec<_> = epoch
        .committee
        .iter()
        .map(|member| member.validator.clone())
        .collect();
    json::to_vec(&norito::json!({
        "chain_id": (native.chain_id()), "network_id": (native.network_id()),
        "genesis_hash": (native.genesis().hash()),
        "signed_genesis_sha256": (hex::encode(iroha_crypto::sha256(native.genesis().encode_wire().unwrap()))),
        "genesis_public_key": (signer().public_key().clone()), "roster": roster, "mode": (epoch.mode),
    })).unwrap()
}
fn config(root: &std::path::Path, native: &NativeFinalityFixture) -> Vec<u8> {
    json::to_vec(&norito::json!({
        "network_id": (native.network_id()), "chain_id": (native.chain_id()),
        "authority": (AccountId::new(signer().public_key().clone()).to_string()),
        "account_chain_discriminant": 753, "torii_url": "http://127.0.0.1:1/", "signing_algorithm": "ed25519",
        "journals": (root.join("journals").to_str().unwrap()),
        "finality_checkpoints": (root.join("checkpoints").to_str().unwrap()),
        "allocation_budget_bytes": (128*1024*1024_u32), "retained_decisions": 3,
        "max_accepted_calls": 1, "max_blocking_workers": 1,
    })).unwrap()
}
fn intent(native: &NativeFinalityFixture) -> SettleAtomic {
    let owner = AccountId::new(signer().public_key().clone());
    let recipient = AccountId::new(
        KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    SettleAtomic::new(
        native.network_id(),
        SettlementId::new(owner.clone(), "mobile_payment".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::with_scope(asset, owner, AssetBalanceScope::Global),
            recipient,
            quantity: Quantity::from(3_u32),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(100).unwrap(),
        Metadata::default(),
    )
}
#[test]
fn original_session_reopens_exact_identity_and_never_dispatches_on_construction() {
    let _guard = ChainDiscriminantGuard::enter(753);
    let native = NativeFinalityFixture::start_with_explicit_parameters("mobile-native-payment");
    let root = tempfile::tempdir().unwrap();
    let config = config(root.path(), &native);
    let genesis = native.genesis().encode_wire().unwrap();
    let pins = pins(&native);
    let key = signer().private_key().to_bytes().1;
    for invalid in [
        &[0u8; 32][..],
        &[1u8; 31][..],
        &[1u8; 33][..],
        key.as_slice(),
    ] {
        assert!(matches!(
            open(&config, &genesis, &pins, &key, b"", invalid),
            Err(ContextError::Invalid)
        ));
    }
    assert!(!root.path().join("journals").exists());
    let session = open(&config, &genesis, &pins, &key, b"", &[21; 32]).unwrap();
    let terms = json::to_vec(&intent(&native)).unwrap();
    let invalid_fees = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap(),
            Quantity::zero(),
        )],
        None,
    );
    assert!(matches!(
        payment(
            session.clone(),
            &terms,
            &json::to_vec(&invalid_fees).unwrap()
        ),
        Err(ContextError::Invalid)
    ));
    assert!(!root.path().join("checkpoints").exists());
    let fees = json::to_vec(&FeePaymentIntent::authority(Vec::new(), None)).unwrap();
    let operation = payment(session.clone(), &terms, &fees).unwrap();
    let identity = operation.original.id();
    assert!(session.storage.load(&identity).unwrap().is_none());
    let run = br#"{"observation_timeout_ms":1000,"poll_interval_ms":10,"max_finality_proof_reads":3,"retransmit_identical_bytes":false,"retry_rejected_step":false}"#;
    let call = super::super::outcomes::start(
        operation.clone(),
        super::super::outcomes::Action::Submit,
        run,
    )
    .unwrap();
    assert!(session.storage.load(&identity).unwrap().is_none());
    assert!(matches!(
        super::super::outcomes::start(
            operation.clone(),
            super::super::outcomes::Action::Recover,
            run
        ),
        Err(super::super::outcomes::Error::Wait(
            super::super::runtime::WaitError::Admission
        ))
    ));
    drop(call);
    let recovered =
        super::super::runtime::Recovery::from(iroha_payment::client::NativePaymentRecovery {
            receipt: None,
            carrier: None,
        });
    let outcome = super::super::outcomes::wait_recovered(operation.clone(), recovered);
    assert!(outcome.failure.is_none());
    assert!(outcome.receipt.is_none());
    assert!(outcome.linked_return.is_none());
    assert!(outcome.carrier.is_none());
    assert!(session.storage.load(&identity).unwrap().is_none());
    drop(operation);
    drop(session);
    let reopened = open(&config, &genesis, &pins, &key, b"", &[21; 32]).unwrap();
    assert_eq!(
        payment(reopened, &terms, &fees).unwrap().original.id(),
        identity
    );
    let other_key = KeyPair::from_seed(vec![43; 32], Algorithm::Ed25519)
        .private_key()
        .to_bytes()
        .1;
    assert!(matches!(
        open(&config, &genesis, &pins, &other_key, b"", &[21; 32]),
        Err(ContextError::Invalid)
    ));
    let mut changed = genesis;
    *changed.last_mut().unwrap() ^= 1;
    assert!(matches!(
        open(&config, &changed, &pins, &key, b"", &[21; 32]),
        Err(ContextError::Finality(_))
    ));
}
#[test]
fn read_only_and_resume_calls_cannot_upgrade_paid_authority() {
    let _guard = ChainDiscriminantGuard::enter(753);
    let native = NativeFinalityFixture::start_with_explicit_parameters("mobile-native-authority");
    let root = tempfile::tempdir().unwrap();
    let session = open(
        &config(root.path(), &native),
        &native.genesis().encode_wire().unwrap(),
        &pins(&native),
        &signer().private_key().to_bytes().1,
        b"",
        &[21; 32],
    )
    .unwrap();
    let operation = payment(
        session,
        &json::to_vec(&intent(&native)).unwrap(),
        &json::to_vec(&FeePaymentIntent::authority(Vec::new(), None)).unwrap(),
    )
    .unwrap();
    let replace = br#"{"observation_timeout_ms":1000,"poll_interval_ms":10,"max_finality_proof_reads":3,"retransmit_identical_bytes":false,"retry_rejected_step":true}"#;
    let resend = br#"{"observation_timeout_ms":1000,"poll_interval_ms":10,"max_finality_proof_reads":3,"retransmit_identical_bytes":true,"retry_rejected_step":false}"#;
    for (action, options) in [
        (super::super::outcomes::Action::Resume, replace.as_slice()),
        (super::super::outcomes::Action::Recover, replace.as_slice()),
        (super::super::outcomes::Action::Recover, resend.as_slice()),
    ] {
        assert!(matches!(
            super::super::outcomes::start(operation.clone(), action, options),
            Err(super::super::outcomes::Error::Invalid)
        ));
    }
}

#[test]
fn return_expiry_is_exact_canonical_u64_without_managed_numeric_rounding() {
    assert_eq!(expiry(b"1").unwrap().get(), 1);
    assert_eq!(expiry(b"18446744073709551615").unwrap().get(), u64::MAX);
    for invalid in [
        b"".as_slice(),
        b"0",
        b"01",
        b"-1",
        b"+1",
        b"1.0",
        b"1 ",
        b"18446744073709551616",
    ] {
        assert!(matches!(expiry(invalid), Err(ContextError::Invalid)));
    }
}
