#[cfg(feature = "bls")]
#[test]
fn block_authenticated_genesis_rejects_invalid_per_transaction_bls_proof() {
    use iroha_data_model::prelude::*;
    let chain_id = ChainId::from("block-authenticated-bls-genesis");
    let genesis_keypair = crate::block::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let unrelated_keypair = crate::block::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let genesis_account = AccountId::new(genesis_keypair.public_key().clone());
    let pop = iroha_crypto::bls_normal_pop_prove(genesis_keypair.private_key())
        .expect("valid BLS proof of possession");
    let mut metadata = Metadata::default();
    metadata.insert(
        "bls_pop".parse().expect("valid BLS PoP metadata key"),
        iroha_primitives::json::Json::new(hex::encode_upper(pop)),
    );
    let mut transaction = TransactionBuilder::new_genesis(
        genesis_account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .with_metadata(metadata)
    .sign(genesis_keypair.private_key());
    transaction.set_signature(iroha_data_model::transaction::TransactionSignature(
        SignatureOf::try_new(unrelated_keypair.private_key(), transaction.payload())
            .expect("unrelated BLS key can sign the fixture payload"),
    ));
    transaction
        .verify_signature()
        .expect_err("fixture transaction proof must not authorize the genesis account");
    let block = SignedBlock::genesis(vec![transaction], genesis_keypair.private_key(), None, None);
    let world = World::with(
        [Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&genesis_account)],
        [Account::new(genesis_account.clone()).build(&genesis_account)],
        [],
    );
    let kura = Kura::blank_kura_for_testing();
    let state = State::new_with_chain_for_testing(
        world,
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
        chain_id.clone(),
    );
    install_test_lane_manifests_for_keypairs(&state, std::slice::from_ref(&genesis_keypair));
    // Genesis root authorization is purpose-specific, independent of ordinary admission.
    let block = with_current_state_confidential_features(
        block,
        &state,
        &[(0, genesis_keypair.private_key())],
    );
    let topology = Topology::new(vec![PeerId::new(genesis_keypair.public_key().clone())]);
    let result = {
        let selected_genesis = block;
        let selected_scope =
            iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::new()
                .root_scope();
        ValidBlock::validate_signed_genesis(
            selected_genesis,
            &topology,
            &genesis_account,
            &TimeSource::new_system(),
            &state,
            iroha_data_model::block::consensus::ConsensusMode::Permissioned,
            selected_scope,
        )
    }
    .unpack(|_| {});
    let Err(error) = result else {
        panic!(
            "a valid genesis block signature must not replace each transaction's authorization proof"
        );
    };
    assert!(matches!(
        *error.1,
        BlockValidationError::InvalidGenesis(InvalidGenesisError::InvalidTransactionSignature)
    ));
}
#[test]
fn check_genesis_block_rejects_multisig_authority_without_unwinding() {
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        prelude::*,
    };
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    let transaction = TransactionBuilder::new_genesis(
        SAMPLE_GENESIS_ACCOUNT_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let block = SignedBlock::genesis(
        vec![transaction],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        None,
    );
    let member = MultisigMember::new(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(), 1)
        .expect("valid member");
    let multisig_genesis =
        AccountId::new_multisig(MultisigPolicy::new(1, vec![member]).expect("valid policy"));
    assert_eq!(
        check_genesis_block(&block, &multisig_genesis),
        Err(InvalidGenesisError::GenesisAuthorityNotSingleKey)
    );
}
#[test]
fn genesis_block_with_da_commitments_uses_header_tree_commitment() {
    use iroha_data_model::prelude::*;
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let tx = TransactionBuilder::new_genesis(
        genesis_account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let record = DaCommitmentRecord::new(
        LaneId::new(0),
        1,
        1,
        BlobDigest::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([0xCC; 32]),
        None,
        RetentionClass::default(),
        StorageTicketId::new([0xDD; 32]),
        checked_da_ack_signature(0xEE),
    );
    let bundle = DaCommitmentBundle::new(vec![record]);
    let tree_commitment = bundle
        .merkle_commitment()
        .expect("non-empty bundle must have a tree commitment");
    let block = SignedBlock::genesis(
        vec![tx],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        Some(bundle),
    );
    assert_eq!(block.header().da_commitments_hash(), Some(tree_commitment));
    assert!(authenticate_genesis_block_intents(&block, &genesis_account).is_ok());
}
#[test]
fn genesis_asset_definition_in_genesis_domain_is_authorized() {
    use iroha_data_model::prelude::*;
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("genesis", "universal").expect("valid domain id"),
        "xor".parse().expect("valid asset name"),
    );
    let asset_name = "xor".to_owned();
    let tx = TransactionBuilder::new_genesis(
        genesis_account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Register::asset_definition(AssetDefinition::numeric(
        asset_definition_id,
        asset_name,
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    ))])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let block = SignedBlock::genesis(
        vec![tx],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        None,
    );
    assert!(authenticate_genesis_block_intents(&block, &genesis_account).is_ok());
}
#[test]
fn signed_genesis_validation_rejects_a_non_genesis_header() {
    let kura = Kura::blank_kura_for_testing();
    let state = State::new_for_testing(World::new(), kura, LiveQueryStore::start_test());
    let leader = crate::block::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![PeerId::new(leader.public_key().clone())]);
    let block: SignedBlock = ValidBlock::new_dummy(leader.private_key()).into();
    let result = {
        let selected_genesis = block;
        let selected_scope =
            iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::new()
                .root_scope();
        ValidBlock::validate_signed_genesis(
            selected_genesis,
            &topology,
            &ALICE_ID,
            &TimeSource::new_system(),
            &state,
            iroha_data_model::block::consensus::ConsensusMode::Permissioned,
            selected_scope,
        )
    }
    .unpack(|_| {});
    assert!(matches!(
        result,
        Err(error)
            if matches!(
                *error.1,
                BlockValidationError::InvalidGenesis(InvalidGenesisError::InvalidHeader)
            )
    ));
}
/// `specs/account_id_commitment.md` section 6.10: the genesis block signature is verified under
/// the first transaction's authority witness once that witness binds the configured genesis
/// account. Every single fault keeps its error. A genesis that is also badly signed reports its
/// structural or authority error (`BadTransactionsAmount`, `UnexpectedAuthority`), which used to
/// be `InvalidSignature`.
/// The forgery input of `specs/account_id_commitment.md` section 4 in a genesis block: as the
/// first transaction, whose witness would otherwise supply the block key, and as a later one.
/// Each is refused as a transaction signature whichever key signs the block, including the
/// genesis key, whose block signature verifies.
#[test]
fn genesis_refuses_a_forged_witness_in_its_first_and_later_transactions() {
    use iroha_data_model::{block::BlockSignatures, prelude::*};
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let genesis_key = SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key();
    let attacker = crate::block::checked_keypair_with_algorithm(iroha_crypto::Algorithm::Ed25519);
    let transaction = |label: &str| {
        TransactionBuilder::new_genesis(
            genesis_account.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, label.to_owned())])
        .sign(genesis_key)
    };
    let forged =
        crate::unit_test_support::forged_witness_transaction(&transaction("forged"), &attacker);
    let signed_by = |mut block: SignedBlock, key: &iroha_crypto::PrivateKey| {
        let hash = block.hash();
        block
            .replace_signatures(
                BlockSignatures::try_from_iter([BlockSignature::new(
                    0,
                    checked_block_signature(key, hash),
                )])
                .expect("one block signature"),
            )
            .expect("replace the fixture block signature");
        block
    };
    let refusal = |block: &SignedBlock| {
        authenticate_genesis_block_intents(block, &genesis_account).unwrap_err()
    };
    let valid = SignedBlock::genesis(
        vec![transaction("first"), transaction("second")],
        genesis_key,
        None,
        None,
    );
    authenticate_genesis_block_intents(&valid, &genesis_account)
        .expect("the honest genesis is authenticated");
    let first = SignedBlock::genesis(
        vec![forged.clone(), transaction("second")],
        genesis_key,
        None,
        None,
    );
    assert_eq!(
        refusal(&first),
        InvalidGenesisError::InvalidTransactionSignature
    );
    assert_eq!(
        refusal(&signed_by(first, attacker.private_key())),
        InvalidGenesisError::InvalidTransactionSignature
    );
    let later = SignedBlock::genesis(vec![transaction("first"), forged], genesis_key, None, None);
    assert_eq!(
        refusal(&later),
        InvalidGenesisError::InvalidTransactionSignature
    );
}

#[test]
fn genesis_signature_is_verified_under_the_first_witness_that_binds_the_genesis_account() {
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        block::BlockSignatures,
        prelude::*,
    };
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let genesis_key = SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key();
    let other = crate::block::checked_keypair_with_algorithm(iroha_crypto::Algorithm::Ed25519);
    let other_account = AccountId::new(other.public_key().clone());
    let transaction = |authority: AccountId, key: &iroha_crypto::PrivateKey| {
        TransactionBuilder::new_genesis(
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
        .sign(key)
    };
    let signed_by = |mut block: SignedBlock, key: &iroha_crypto::PrivateKey| {
        let hash = block.hash();
        block
            .replace_signatures(
                BlockSignatures::try_from_iter([BlockSignature::new(
                    0,
                    checked_block_signature(key, hash),
                )])
                .expect("one block signature"),
            )
            .expect("replace the fixture block signature");
        block
    };
    let refusal = |block: &SignedBlock| {
        authenticate_genesis_block_intents(block, &genesis_account).unwrap_err()
    };

    let valid = SignedBlock::genesis(
        vec![transaction(genesis_account.clone(), genesis_key)],
        genesis_key,
        None,
        None,
    );
    authenticate_genesis_block_intents(&valid, &genesis_account)
        .expect("the bound genesis witness signs the block");
    // A block signed by another key.
    assert_eq!(
        refusal(&signed_by(valid.clone(), other.private_key())),
        InvalidGenesisError::InvalidSignature
    );

    // A first transaction whose witness binds another account, whichever key signs the block.
    let foreign = SignedBlock::genesis(
        vec![transaction(other_account.clone(), other.private_key())],
        genesis_key,
        None,
        None,
    );
    let first = foreign.external_transactions().next().unwrap();
    assert!(
        !first
            .bound_authority_witness()
            .expect("the first witness binds its own authority")
            .view()
            .binds(&genesis_account)
    );
    assert_eq!(refusal(&foreign), InvalidGenesisError::UnexpectedAuthority);
    let self_signed = signed_by(foreign, other.private_key());
    assert_eq!(
        refusal(&self_signed),
        InvalidGenesisError::UnexpectedAuthority
    );

    // A multisig genesis authority over the genesis key keeps its not-single-key refusal.
    let member = MultisigMember::new(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(), 1)
        .expect("valid member");
    let multisig = AccountId::new_multisig(MultisigPolicy::new(1, vec![member]).expect("policy"));
    assert_eq!(
        authenticate_genesis_block_intents(&valid, &multisig).unwrap_err(),
        InvalidGenesisError::GenesisAuthorityNotSingleKey
    );

    // An empty genesis, refused by its transaction count whichever key signs it.
    let empty = SignedBlock::presigned(
        BlockSignature::new(0, checked_block_signature(genesis_key, valid.hash())),
        valid.header(),
        Vec::new(),
    );
    let empty = signed_by(empty, genesis_key);
    assert_eq!(refusal(&empty), InvalidGenesisError::BadTransactionsAmount);
    assert_eq!(
        refusal(&signed_by(empty, other.private_key())),
        InvalidGenesisError::BadTransactionsAmount
    );
}

/// A genesis signature or key this node could not check is no verdict on the genesis: it
/// defers the block (unit B9, inside B3). A message with no canonical encoding and every
/// completed refusal stay invalid. Every build with `iroha_core` has every verifier and key
/// parser, so the maps are checked on the errors the verifiers return.
#[test]
fn a_genesis_signature_this_node_cannot_check_defers_and_a_refused_one_stays_invalid() {
    use iroha_crypto::{Algorithm, CryptoOperation, UnsupportedImplementation};
    use iroha_data_model::{
        account::WitnessKeyError,
        transaction::signed::{EncodeRefusal, TransactionSignatureError},
    };
    use ivm::error::ExecutionDeferral;
    let missing = UnsupportedImplementation {
        algorithm: Algorithm::Secp256k1,
        operation: CryptoOperation::VerifySignature,
    };
    let unavailable = ExecutionDeferral::CryptoImplementationUnavailable(missing);
    let unchecked = InvalidGenesisError::SignatureUnchecked;
    assert_eq!(
        genesis_transaction_signature_error(&TransactionSignatureError::UnsupportedImplementation(
            missing
        )),
        unchecked(unavailable)
    );
    assert_eq!(
        genesis_transaction_signature_error(&TransactionSignatureError::MessageUnencoded(
            EncodeRefusal::EncodeWork
        )),
        unchecked(ExecutionDeferral::ActiveMemoryCapacity)
    );
    assert_eq!(
        genesis_transaction_signature_error(&TransactionSignatureError::MessageUnencoded(
            EncodeRefusal::Allocation
        )),
        unchecked(ExecutionDeferral::AllocationUnavailable)
    );
    assert_eq!(
        genesis_transaction_signature_error(&TransactionSignatureError::MessageUnencoded(
            EncodeRefusal::NoCanonicalEncoding
        )),
        InvalidGenesisError::InvalidTransactionSignature
    );
    assert_eq!(
        genesis_block_signature_error(iroha_crypto::Error::UnsupportedImplementation(missing)),
        unchecked(unavailable)
    );
    assert_eq!(
        genesis_block_signature_error(iroha_crypto::Error::BadSignature),
        InvalidGenesisError::InvalidSignature
    );
    assert_eq!(
        genesis_key_error(WitnessKeyError::UnsupportedImplementation(missing)),
        unchecked(unavailable)
    );
    assert_eq!(
        genesis_key_error(WitnessKeyError::NotSingleKey),
        InvalidGenesisError::InvalidSignature
    );
    let BlockValidationError::ExecutionDeferred(local) =
        BlockValidationError::from(unchecked(unavailable))
    else {
        panic!("a local refusal is no verdict on the genesis");
    };
    assert_eq!(local.reason(), unavailable);
    assert!(matches!(
        BlockValidationError::from(InvalidGenesisError::InvalidTransactionSignature),
        BlockValidationError::InvalidGenesis(InvalidGenesisError::InvalidTransactionSignature)
    ));
}

/// The real refused input of the genesis sites (the block.rs part of unit B9, carried by B3):
/// a valid genesis transaction whose signed message this node cannot encode within its
/// encode-work allowance. The verifier's own refusal keeps its local cause through the genesis
/// maps, so this node defers the genesis block, and the authenticated output source defers the
/// input, instead of calling a valid genesis invalid. Outside the scope the same genesis
/// authenticates.
#[test]
fn a_valid_genesis_whose_signed_message_this_node_cannot_encode_defers() {
    use iroha_data_model::{
        prelude::*,
        transaction::signed::{EncodeRefusal, TransactionSignatureError},
    };
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    use ivm::error::ExecutionDeferral;
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let genesis_key = SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key();
    let transaction = TransactionBuilder::new_genesis(
        genesis_account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .sign(genesis_key);
    let valid = SignedBlock::genesis(vec![transaction.clone()], genesis_key, None, None);
    authenticate_genesis_block_intents(&valid, &genesis_account)
        .expect("outside a scope the genesis authenticates");
    let under_an_allowance = |operations: usize| {
        let allowance = norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: operations,
            max_depth: usize::MAX,
        };
        let mut outcome = None;
        let _ = norito::core::with_bounded_encode_work(allowance, || {
            outcome = Some(transaction.verify_signature());
            Ok(())
        });
        outcome.expect("the check ran inside the scope")
    };
    let mut refused_allowances = 0;
    for operations in 0.. {
        let Err(refused) = under_an_allowance(operations) else {
            break;
        };
        assert_eq!(
            refused,
            TransactionSignatureError::MessageUnencoded(EncodeRefusal::EncodeWork),
            "an allowance of {operations} operations is this node's refusal"
        );
        let unchecked = genesis_transaction_signature_error(&refused);
        assert_eq!(
            unchecked,
            InvalidGenesisError::SignatureUnchecked(ExecutionDeferral::ActiveMemoryCapacity)
        );
        let BlockValidationError::ExecutionDeferred(local) = BlockValidationError::from(unchecked)
        else {
            panic!("a local encode refusal is no verdict on the genesis");
        };
        assert_eq!(local.reason(), ExecutionDeferral::ActiveMemoryCapacity);
        assert_eq!(
            crate::tx::signature_deferral(&refused),
            Some(ExecutionDeferral::ActiveMemoryCapacity),
            "the authenticated output source defers the same input"
        );
        refused_allowances += 1;
        assert!(
            operations < 1 << 20,
            "a finite allowance verifies the signature"
        );
    }
    assert!(
        refused_allowances > 0,
        "an empty allowance cannot encode the signed message"
    );
}

/// A signed, cold genesis exercises the header and entrypoint projections,
/// both proof-policy hashes, both DA leaves and the transaction signature.
#[test]
fn genesis_commitments_defer_at_every_insufficient_encode_allowance() {
    use iroha_data_model::{
        block::{BlockSignatures, decode_framed_signed_block},
        da::pin_intent::DaPinIntentBundle,
        prelude::*,
    };
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};
    let account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let key = &*SAMPLE_GENESIS_ACCOUNT_KEYPAIR;
    let tx = TransactionBuilder::new_genesis(
        account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .sign(key.private_key());
    let ticket = StorageTicketId::new([0xD8; 32]);
    let manifest = ManifestDigest::new([0xA9; 32]);
    let auth = crate::da::signed_test_ingest_authorization(
        iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"DA fixture",
        ))),
        key,
        LaneId::SINGLE,
        1,
        1,
        1,
    );
    let record = crate::da::test_pin_commitment(&auth, ticket, manifest);
    let pin = crate::da::signed_test_pin_intent(auth, key, ticket, manifest, None);
    let mut block = SignedBlock::genesis(
        vec![tx],
        key.private_key(),
        None,
        Some(DaCommitmentBundle::new(vec![record])),
    );
    block.set_da_pin_intents(Some(DaPinIntentBundle::new(vec![pin])));
    let signature = checked_block_signature(key.private_key(), block.hash());
    block
        .replace_signatures(
            BlockSignatures::try_from_iter([BlockSignature::new(0, signature)]).unwrap(),
        )
        .unwrap();
    // The builder precomputes the transaction identity. Decode to exercise its cold path.
    let block = decode_framed_signed_block(&block.encode_wire().unwrap()).unwrap();
    crate::da::sweep_da_commitment_encode_work(|| {
        authenticate_genesis_block_intents(&block, &account)
            .map(drop)
            .map_err(|error| match BlockValidationError::from(error) {
                BlockValidationError::ExecutionDeferred(original) => original.reason(),
                verdict => panic!("a refused encode is no genesis verdict: {verdict:?}"),
            })
    });
    authenticate_genesis_block_intents(&block, &account).expect("same bytes after relief");
}

#[test]
fn genesis_commitment_refusals_preserve_allocation_and_noncanonical_causes() {
    use ivm::error::ExecutionDeferral;
    assert_eq!(
        genesis_commitment_error(
            &norito::Error::AllocationFailed { bytes: 1 },
            InvalidGenesisError::DaPinIntentMismatch
        ),
        InvalidGenesisError::SignatureUnchecked(ExecutionDeferral::AllocationUnavailable)
    );
    for mismatch in [
        InvalidGenesisError::InvalidSignature,
        InvalidGenesisError::MerkleRootMismatch,
        InvalidGenesisError::DaProofPolicyMismatch,
        InvalidGenesisError::DaCommitmentMismatch,
        InvalidGenesisError::DaPinIntentMismatch,
    ] {
        assert_eq!(
            genesis_commitment_error(&norito::Error::NonCanonicalEncoding, mismatch.clone()),
            mismatch
        );
    }
}
