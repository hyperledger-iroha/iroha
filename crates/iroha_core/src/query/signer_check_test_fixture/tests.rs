//! Public test facade retains exact native outcomes and its own real finalized parent chain.
use super::*;
use crate::query::{
    signer_custody_history::{AccountPurpose, control_head_key},
    signer_finality::verify_signer_finality_v1,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    IntoKeyValue, Level, Registrable,
    account::{Account, AccountId},
    isi::{InstructionBox, Log, sorafs::MutateSorafsFinalPromotionAccountCustody},
    sorafs::final_promotion_account_custody::FinalPromotionAccountCustodyActionV1,
    transaction::{FeePaymentIntent, TransactionBuilder, TransactionEntrypoint},
};
use std::{
    num::NonZeroUsize,
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};

fn key() -> KeyPair {
    KeyPair::try_from_seed(vec![0xA1; 32], Algorithm::Ed25519).unwrap()
}
fn world() -> World {
    let authority = AccountId::new(key().public_key().clone());
    let (id, account) = Account::new(authority.clone())
        .build(&authority)
        .into_key_value();
    let mut world = World::new();
    world.accounts.insert(id, account);
    world
}
fn signed(fixture: &NativeCheckTestFixtureV1, instruction: InstructionBox) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        *fixture.state().network_id_ref(),
        AccountId::new(key().public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(1_000));
    builder
        .with_instructions([instruction])
        .try_sign(key().private_key())
        .unwrap()
}

#[test]
fn test_facade_retains_exact_executed_results_membership_and_real_finalized_parents() {
    let mut fixture = NativeCheckTestFixtureV1::new(world());
    assert!(fixture.finalized_floor().is_none());
    let state = Arc::clone(fixture.state());
    let success = signed(
        &fixture,
        Log::new(Level::INFO, "native fixture".into()).into(),
    );
    let failure = signed(
        &fixture,
        MutateSorafsFinalPromotionAccountCustody {
            deployment_id: "promotion-primary".into(),
            expected_control_revision: 0,
            expected_control_digest: [0; 32],
            action: FinalPromotionAccountCustodyActionV1::Configure(Vec::new()),
        }
        .into(),
    );
    let transactions = [success, failure];
    assert_eq!(fixture.commit(1_000, transactions.to_vec()), [true, false]);
    assert!(Arc::ptr_eq(&state, fixture.state()));
    let first = fixture.finalized_floor().unwrap();
    assert_eq!(first.0, 1);
    let block = state
        .block_by_height(NonZeroUsize::new(1).unwrap())
        .unwrap();
    for (index, signed) in transactions.into_iter().enumerate() {
        assert!(state.has_committed_entrypoint(signed.hash_as_entrypoint()));
        assert_eq!(
            block.entrypoint_cloned_at(index),
            Some(TransactionEntrypoint::External(signed))
        );
        assert_eq!(block.results().nth(index).unwrap().0.is_ok(), index == 0);
    }
    let finalized = &fixture.finalized[0];
    assert_eq!(
        finalized
            .proof()
            .finality_artifact
            .height_context
            .roster
            .len(),
        4
    );
    assert_eq!(
        finalized.proof().finality_artifact.commit_qc.signers.len(),
        3
    );
    finalized.proof().finality_artifact.verify().unwrap();
    verify_signer_finality_v1(&state.view(), first.0, first.1).unwrap();
    assert!(fixture.commit(2_000, Vec::new()).is_empty());
    let second = fixture.finalized_floor().unwrap();
    assert_eq!(second.0, 2);
    assert_ne!(second.1, first.1);
    assert_eq!(
        fixture.finalized[1].block().header().prev_block_hash(),
        Some(block.hash())
    );
    verify_signer_finality_v1(&state.view(), second.0, second.1).unwrap();
}

#[test]
fn test_facade_rejects_preseeded_history_and_foreign_network_before_publication() {
    let mut seeded = world();
    seeded.smart_contract_state.insert(
        control_head_key::<AccountPurpose>("promotion-primary").unwrap(),
        vec![1],
    );
    assert!(catch_unwind(AssertUnwindSafe(|| NativeCheckTestFixtureV1::new(seeded))).is_err());
    let mut fixture = NativeCheckTestFixtureV1::new(world());
    let original = signed(
        &fixture,
        Log::new(Level::INFO, "network fixture".into()).into(),
    );
    let mut payload = original.payload().clone();
    payload.domain = iroha_data_model::transaction::TransactionDomain::Genesis;
    let foreign = TransactionBuilder::from_genesis_payload(payload)
        .unwrap()
        .try_sign(key().private_key())
        .unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| fixture.commit(1_000, vec![foreign]))).is_err());
    assert!(fixture.finalized_floor().is_none());
    assert_eq!(fixture.state().committed_height(), 0);
    assert_eq!(fixture.commit(1_000, vec![original]), [true]);
}
