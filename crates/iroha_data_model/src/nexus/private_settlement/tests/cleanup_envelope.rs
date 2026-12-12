//! Complete original-authority cleanup envelope measurements, not proof qualification.

use super::*;
use crate::{
    isi::private_settlement::{
        AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1,
        RegisterAtomicPrivateSettlementPrepareV1,
    },
    privacy::{
        PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1,
        PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1,
        validate_private_settlement_sponsor_v1,
    },
    transaction::{FeeChargeKind, FeeChargeLimit, SignedTransaction, TransactionBuilder},
};
use std::{
    num::{NonZeroU32, NonZeroU64},
    time::Duration,
};

fn original_barrier(sponsor: AccountId, legs: usize) -> PrivateSettlementPrepareBarrierV1 {
    // Reuse the existing maximum-shape fixture. Its proof/certificate bytes are synthetic;
    // this test measures transport and genuinely signs the complete sponsor transactions.
    prepared_barrier(sponsor, measured_receipt(legs))
}

/// The measured fixture turned into an account-bridge bundle: cohort pools, one distinct
/// global asset per leg and every delta bound to the returned ordinary-account plan.
fn account_receipt(
    legs: usize,
) -> (
    PrivateSettlementReceiptV1,
    super::super::account_bridge::PrivateSettlementAccountBatchV1,
) {
    use super::super::account_bridge::{
        PrivateSettlementAccountBatchV1, PrivateSettlementAccountRowV1,
        private_settlement_account_pools_v1,
    };
    let mut receipt = measured_receipt(legs);
    let network_id = receipt.manifest.network_id;
    let domain = iroha_model_base::domain::DomainId::try_new("bank", "universal").unwrap();
    let assets: Vec<_> = (0..legs)
        .map(|index| {
            crate::asset::AssetDefinitionId::derive_from_components(
                domain.clone(),
                format!("asset{index}").parse().unwrap(),
            )
        })
        .collect();
    let account = |seed: u8| {
        AccountId::new(
            KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    };
    let (payer, recipient) = (account(0x61), account(0x62));
    let row = |ticket: usize, asset: &crate::asset::AssetDefinitionId, owner: &AccountId| {
        let mut tag = [0; 32];
        tag[..8].copy_from_slice(&(ticket as u64).to_be_bytes());
        PrivateSettlementAccountRowV1 {
            ticket: tag,
            bucket: crate::asset::AssetId::new(asset.clone(), owner.clone()),
            atomic_scale: 0,
            quantity: iroha_primitives::numeric::Quantity::from(1_000_u32),
        }
    };
    let batch = PrivateSettlementAccountBatchV1 {
        network_id,
        debits: (0..legs)
            .map(|i| row(2 * i + 1, &assets[i], &payer))
            .collect(),
        credits: (0..legs)
            .map(|i| row(2 * i + 2, &assets[i], &recipient))
            .collect(),
    };
    let routes: Vec<_> = receipt.manifest.legs.iter().map(|leg| leg.route).collect();
    let pools = private_settlement_account_pools_v1(network_id, &routes, &assets).unwrap();
    for ((commitment, leg), pool) in receipt
        .manifest
        .legs
        .iter_mut()
        .zip(&mut receipt.legs)
        .zip(pools)
    {
        commitment.pool_id = pool;
        leg.delta.pool_id = pool;
    }
    let digest = batch
        .authorization_for_pools(
            receipt
                .manifest
                .legs
                .iter()
                .map(|leg| (leg.route, leg.pool_id)),
        )
        .unwrap();
    for leg in &mut receipt.legs {
        leg.delta.account_batch_digest = Some(Hash::new(digest));
    }
    (receipt, batch)
}

fn prepared_barrier(
    sponsor: AccountId,
    mut receipt: PrivateSettlementReceiptV1,
) -> PrivateSettlementPrepareBarrierV1 {
    receipt.manifest.sponsor = sponsor;
    let asset = crate::asset::AssetDefinitionId::from_uuid_bytes([
        0x51, 0x51, 0x51, 0x51, 0x51, 0x51, 0x41, 0x51, 0x81, 0x51, 0x51, 0x51, 0x51, 0x51, 0x51,
        0x51,
    ])
    .unwrap();
    let largest_amount: iroha_primitives::numeric::Quantity = concat!(
        "670390396497129854978701249910292306373968291029619668886178072186088201503677",
        "3488400937149083451713845015929093243025426876941405973284973216824503042047",
    )
    .parse()
    .unwrap();
    receipt.manifest.public_fee_intent = FeePaymentIntent::authority(
        vec![
            FeeChargeLimit::new(FeeChargeKind::Nexus, asset.clone(), largest_amount.clone()),
            FeeChargeLimit::new(FeeChargeKind::PipelineGas, asset, largest_amount),
        ],
        Some(NonZeroU64::MAX),
    );
    receipt.manifest.fee_intent_digest = receipt.manifest.computed_fee_intent_digest().unwrap();
    receipt.manifest.bundle_id = receipt.manifest.computed_bundle_id().unwrap();
    for (commitment, leg) in receipt.manifest.legs.iter_mut().zip(&mut receipt.legs) {
        leg.delta.bundle_id = receipt.manifest.bundle_id;
        commitment.delta_digest = leg.delta.digest().unwrap();
    }
    let digest = receipt.manifest.manifest_digest().unwrap();
    for leg in &mut receipt.legs {
        leg.prepare.body.bundle_id = receipt.manifest.bundle_id;
        leg.prepare.body.manifest_digest = digest;
        leg.prepare.body.delta_digest = leg.delta.digest().unwrap();
    }
    let mut barrier = PrivateSettlementPrepareBarrierV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        manifest: receipt.manifest,
        authority_catalog: receipt.authority_catalog,
        deltas: receipt.legs.iter().map(|leg| leg.delta.clone()).collect(),
        prepare_certificates: receipt.legs.iter().map(|leg| leg.prepare.clone()).collect(),
        prepared_bundle_digest: hash(1),
    };
    barrier.prepared_bundle_digest = barrier.computed_prepared_bundle_digest().unwrap();
    barrier.validate_shape().unwrap();
    barrier
}

// The phase certificates have the measured wire shape. The sponsor signs the complete
// Finalize independently of Register's continuation projection.
fn commit_bundle(barrier: &PrivateSettlementPrepareBarrierV1) -> PrivateSettlementCommitBundleV1 {
    PrivateSettlementCommitBundleV1 {
        version: barrier.version,
        manifest: barrier.manifest.clone(),
        authority_catalog: barrier.authority_catalog.clone(),
        legs: barrier
            .deltas
            .iter()
            .zip(&barrier.prepare_certificates)
            .map(|(delta, prepare)| {
                let mut commit = prepare.clone();
                commit.body.phase = PrivateSettlementPhaseV1::Commit;
                commit.body.prepared_bundle_digest = barrier.prepared_bundle_digest;
                PrivateSettlementLegReceiptV1 {
                    delta: delta.clone(),
                    prepare: prepare.clone(),
                    commit,
                }
            })
            .collect(),
    }
}

fn builder(
    barrier: &PrivateSettlementPrepareBarrierV1,
    instruction: impl Into<crate::isi::InstructionBox>,
) -> TransactionBuilder {
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    for name in ["tx_sequence", "expires_at_height"] {
        metadata.insert(
            name.parse().unwrap(),
            iroha_primitives::json::Json::new(u64::MAX),
        );
    }
    let mut builder = TransactionBuilder::new(
        barrier.manifest.network_id,
        barrier.manifest.sponsor.clone(),
        barrier.manifest.public_fee_intent.clone(),
    )
    .with_metadata(metadata)
    .with_instructions([instruction.into()]);
    builder.set_nonce(NonZeroU32::MAX);
    builder.set_creation_time(Duration::from_millis(u64::MAX - 1_000));
    builder.set_ttl(Duration::from_millis(1_000));
    builder
}

fn signed(
    barrier: &PrivateSettlementPrepareBarrierV1,
    instruction: impl Into<crate::isi::InstructionBox>,
    key: &KeyPair,
) -> SignedTransaction {
    TransactionBuilder::new(
        barrier.manifest.network_id,
        barrier.manifest.sponsor.clone(),
        barrier.manifest.public_fee_intent.clone(),
    )
    .with_instructions([instruction.into()])
    .sign(key.private_key())
}

fn bytes(transaction: &SignedTransaction) -> usize {
    SignedTransaction::canonical_frame_len_from_wire_len_v1(
        transaction.encode_wire_v1().unwrap().len(),
    )
    .unwrap()
}

#[test]
fn original_large_roster_cleanup_fits_the_complete_admitted_carrier_envelope() {
    let count = PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1;
    let signers: Vec<_> = (0..count)
        .map(|index| {
            let mut seed = vec![0x4c; 32];
            seed[..8].copy_from_slice(&(index as u64).to_le_bytes());
            KeyPair::from_seed(seed, Algorithm::MlDsa87)
        })
        .collect();
    let signing_members: Vec<_> = signers
        .iter()
        .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
        .collect();
    // Non-signing public members remain part of the exact original controller. The account
    // codec accepts these canonical ML-DSA-87 public encodings; no private keys are invented.
    let (_, template) = signers[0].public_key().to_bytes();
    let extra: Vec<_> = (0_u64..2_048)
        .map(|index| {
            let mut public = template.to_vec();
            public[..32].copy_from_slice(Hash::new(index.to_le_bytes()).as_ref());
            MultisigMember::new(
                iroha_crypto::PublicKey::from_bytes(Algorithm::MlDsa87, &public).unwrap(),
                1,
            )
            .unwrap()
        })
        .collect();
    let policy = |additional: usize| {
        MultisigPolicy::new(
            u16::try_from(count).unwrap(),
            signing_members
                .iter()
                .cloned()
                .chain(extra[..additional].iter().cloned())
                .collect(),
        )
        .unwrap()
    };
    let sponsor = |additional: usize| AccountId::new_multisig(policy(additional));
    let initial = original_barrier(sponsor(0), ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1);
    let register_builder = |barrier: &PrivateSettlementPrepareBarrierV1| {
        builder(
            barrier,
            RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
        )
    };
    let signed = register_builder(&initial)
        .try_sign_multisig_with_policy(&policy(0), signers.iter().map(KeyPair::private_key))
        .unwrap();
    signed.verify_signature().unwrap();
    let limit = usize::try_from(PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1).unwrap();
    assert!(bytes(&signed) < limit);
    let continuation_bytes = |transaction: &SignedTransaction| {
        let crate::transaction::Executable::Instructions(instructions) = transaction.instructions()
        else {
            panic!("expected a direct Register");
        };
        let register = instructions[0]
            .as_any()
            .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
            .unwrap();
        let continuation = private_settlement_required_continuation_bytes_v1(transaction, register)
            .expect("reserve the original Finalize and Abort frames");
        usize::try_from(continuation).unwrap()
    };
    assert!(continuation_bytes(&signed) <= limit);

    // Counting reuses fixed-width signature encodings only as a transport probe. It never
    // verifies or submits these substituted messages. The selected originals are signed below.
    let measured = |additional| {
        let barrier = original_barrier(sponsor(additional), ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1);
        let probe = register_builder(&barrier)
            .with_multisig_signatures(signed.multisig_signatures().unwrap().clone())
            .build_with_signature(signed.signature().payload().clone());
        bytes(&probe).max(continuation_bytes(&probe))
    };
    assert!(measured(extra.len()) > limit);
    let (mut fitting, mut refused) = (0, extra.len());
    while fitting + 1 < refused {
        let middle = usize::midpoint(fitting, refused);
        if measured(middle) <= limit {
            fitting = middle;
        } else {
            refused = middle;
        }
    }
    let barrier = original_barrier(sponsor(fitting), ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1);
    validate_private_settlement_sponsor_v1(&barrier.manifest.sponsor).unwrap();
    assert!(
        fitting > count,
        "the account retains many original non-signing members"
    );
    let fitting_policy = policy(fitting);
    let sign = |builder: TransactionBuilder| {
        let tx = builder
            .try_sign_multisig_with_policy(
                &fitting_policy,
                signers.iter().map(KeyPair::private_key),
            )
            .unwrap();
        tx.verify_signature().unwrap();
        assert_eq!(tx.signature_count(), count);
        assert_eq!(tx.authority(), &barrier.manifest.sponsor);
        assert_eq!(tx.fee_payment_intent(), &barrier.manifest.public_fee_intent);
        tx
    };
    let register = sign(register_builder(&barrier));
    let finalize = sign(builder(
        &barrier,
        FinalizeAtomicPrivateSettlementV1::new(commit_bundle(&barrier)),
    ));
    let abort = sign(builder(
        &barrier,
        AbortAtomicPrivateSettlementV1::new(
            barrier.manifest.clone(),
            PrivateSettlementAbortReasonV1::Expired,
        ),
    ));
    let reserved = continuation_bytes(&register);
    let next = measured(fitting + 1);
    let (register, finalize, abort) = (bytes(&register), bytes(&finalize), bytes(&abort));
    assert!(register <= limit);
    assert!(finalize <= reserved && abort <= reserved);
    assert!(reserved <= limit && next > limit);
    assert!(abort < register && register < finalize);
    eprintln!(
        "PRIVATE_CLEANUP_ENVELOPE signers={count} original_members={} legs={} register={register} finalize={finalize} abort={abort} reserved={reserved} next_member_reserved={next} ceiling={limit}",
        count + fitting,
        ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1,
    );
}

#[test]
fn account_bridge_register_reserves_the_finalize_with_its_exact_account_plan() {
    let key = KeyPair::from_seed(vec![0x5a; 32], Algorithm::Ed25519);
    let sponsor = AccountId::new(key.public_key().clone());
    let legs = 3;
    let (receipt, batch) = account_receipt(legs);
    let barrier = prepared_barrier(sponsor.clone(), receipt);
    let register =
        RegisterAtomicPrivateSettlementPrepareV1::for_accounts(barrier.clone(), batch.clone())
            .unwrap();
    let reserved = private_settlement_required_continuation_bytes_v1(
        &signed(&barrier, register.clone(), &key),
        &register,
    )
    .unwrap();

    // The same bundle without a plan reserves for a Finalize that carries none.
    let mut plain = barrier.clone();
    for delta in &mut plain.deltas {
        delta.account_batch_digest = None;
    }
    let plain_register = RegisterAtomicPrivateSettlementPrepareV1::new(plain.clone());
    let plain_reserved = private_settlement_required_continuation_bytes_v1(
        &signed(&plain, plain_register.clone(), &key),
        &plain_register,
    )
    .unwrap();
    let plan_bytes = norito::encode_canonical(&batch).unwrap().len() as u64;
    assert!(
        reserved >= plain_reserved + plan_bytes,
        "the reservation covers the account plan: {reserved} < {plain_reserved} + {plan_bytes}"
    );

    // The real Finalize of this bundle fits what Register reserved.
    let bundle = commit_bundle(&barrier);
    let finalize = FinalizeAtomicPrivateSettlementV1::for_accounts(bundle, batch.clone()).unwrap();
    assert!(bytes(&signed(&barrier, finalize, &key)) as u64 <= reserved);

    // A bridge Register must carry exactly the plan its deltas authorize.
    let bare = RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone());
    assert!(bare.account_authorization().is_err());
    assert!(
        private_settlement_required_continuation_bytes_v1(
            &signed(&barrier, bare.clone(), &key),
            &bare
        )
        .is_err()
    );
    let mut substituted = batch.clone();
    substituted.credits[0].quantity = iroha_primitives::numeric::Quantity::from(999_u32);
    substituted.debits[0].quantity = iroha_primitives::numeric::Quantity::from(999_u32);
    assert!(
        RegisterAtomicPrivateSettlementPrepareV1::for_accounts(barrier.clone(), substituted)
            .is_err()
    );
    let mut foreign = batch.clone();
    foreign.network_id = network(0x77);
    assert!(
        RegisterAtomicPrivateSettlementPrepareV1::for_accounts(barrier.clone(), foreign).is_err()
    );
    assert!(
        RegisterAtomicPrivateSettlementPrepareV1::for_accounts(plain, batch.clone()).is_err(),
        "a plan cannot ride on a bundle whose deltas authorize none"
    );
    let mut truncated = barrier;
    truncated.deltas.pop();
    assert!(RegisterAtomicPrivateSettlementPrepareV1::for_accounts(truncated, batch).is_err());
}

#[test]
fn account_bridge_finalize_requires_the_plan_its_certified_deltas_authorize() {
    let (receipt, batch) = account_receipt(3);
    let bundle = PrivateSettlementCommitBundleV1 {
        version: receipt.version,
        manifest: receipt.manifest.clone(),
        authority_catalog: receipt.authority_catalog.clone(),
        legs: receipt.legs.clone(),
    };
    let expected = batch
        .authorization_for_pools(
            bundle
                .manifest
                .legs
                .iter()
                .map(|leg| (leg.route, leg.pool_id)),
        )
        .unwrap();
    let finalize =
        FinalizeAtomicPrivateSettlementV1::for_accounts(bundle.clone(), batch.clone()).unwrap();
    assert_eq!(finalize.account_authorization(), Ok(Some(expected)));

    assert!(
        FinalizeAtomicPrivateSettlementV1::new(bundle.clone())
            .account_authorization()
            .is_err(),
        "an account bundle cannot finalize without its plan"
    );
    let mut foreign = batch.clone();
    foreign.network_id = network(0x77);
    assert!(FinalizeAtomicPrivateSettlementV1::for_accounts(bundle.clone(), foreign).is_err());
    let mut other_cohort = bundle.clone();
    other_cohort.manifest.legs[0].pool_id = crate::privacy::PrivacyPoolIdV1::new([0x55; 32]);
    assert!(
        FinalizeAtomicPrivateSettlementV1::for_accounts(other_cohort, batch.clone()).is_err(),
        "the pools must be the cohort of exactly these routes and assets"
    );
    let mut substituted_delta = bundle.clone();
    substituted_delta.legs[1].delta.account_batch_digest = Some(Hash::new([0x56]));
    assert!(
        FinalizeAtomicPrivateSettlementV1::for_accounts(substituted_delta, batch.clone()).is_err()
    );
    let mut plain = bundle.clone();
    for leg in &mut plain.legs {
        leg.delta.account_batch_digest = None;
    }
    assert_eq!(
        FinalizeAtomicPrivateSettlementV1::new(plain.clone()).account_authorization(),
        Ok(None)
    );
    assert!(
        FinalizeAtomicPrivateSettlementV1::for_accounts(plain, batch.clone()).is_err(),
        "a plan cannot ride on a bundle whose deltas authorize none"
    );
    let mut short = bundle;
    short.legs.pop();
    assert!(FinalizeAtomicPrivateSettlementV1::for_accounts(short, batch).is_err());
}
