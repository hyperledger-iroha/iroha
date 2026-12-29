use std::{num::NonZeroU32, ptr};

use iroha_data_model::{
    asset::AssetId,
    nexus::DataSpaceId,
    proof::{ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyId},
    smart_contract::ContractAddress,
    transaction::{
        executable::{ContractArgumentRecord, ContractInvocation, IvmBytecode},
        signed::{MultisigSignatures, TransactionBuilder},
    },
};

use super::*;

fn fixture_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("valid deterministic Ed25519 fixture")
}

fn scaffold_transaction(
    authority_keypair: &KeyPair,
    executable: Executable,
    configure: impl FnOnce(&mut TransactionBuilder),
) -> SignedTransaction {
    let authority = AccountId::new(authority_keypair.public_key().clone());
    let mut builder = TransactionBuilder::new(
        ChainId::from("detached-bridge-test"),
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(9_000_000)),
    )
    .with_executable(executable)
    .with_metadata({
        let mut metadata = Metadata::default();
        metadata.insert(
            "nested".parse().expect("metadata key"),
            Json::from_raw_json("{\"z\":2,\"a\":[true,null]}".to_owned())
                .expect("valid nested JSON fixture"),
        );
        metadata
    });
    builder.set_creation_time(Duration::from_millis(1_700_000_000_123));
    builder.set_ttl(Duration::from_millis(60_000));
    configure(&mut builder);
    let placeholder = fixture_keypair(0xA1);
    builder
        .try_sign(placeholder.private_key())
        .expect("placeholder scaffold signature")
        .with_authority(authority)
}

fn contract_scaffold(authority_keypair: &KeyPair) -> SignedTransaction {
    let authority = AccountId::new(authority_keypair.public_key().clone());
    let contract_address = ContractAddress::derive(0x1234, &authority, 7, DataSpaceId::UNIVERSAL)
        .expect("contract address");
    let invocation = ContractInvocation {
        contract_address,
        expected_code_hash: iroha_crypto::Hash::new(b"detached-contract-code"),
        entrypoint: "pay".to_owned(),
        arguments: Some(
            ContractArgumentRecord::try_new(vec![0x01, 0x02, 0x03])
                .expect("bounded contract arguments"),
        ),
    };
    scaffold_transaction(
        authority_keypair,
        Executable::ContractCall(invocation),
        |_| {},
    )
}

fn transfer_scaffold(authority_keypair: &KeyPair, scoped: bool) -> SignedTransaction {
    let authority = AccountId::new(authority_keypair.public_key().clone());
    let destination = AccountId::new(fixture_keypair(0xB2).public_key().clone());
    let definition = AssetDefinitionId::new(
        DomainId::try_new("wallet", "universal").expect("domain"),
        "coin".parse().expect("asset name"),
    );
    let asset = if scoped {
        AssetId::with_scope(
            definition,
            authority,
            AssetBalanceScope::Dataspace(DataSpaceId::new(42)),
        )
    } else {
        AssetId::new(definition, authority)
    };
    let transfer: InstructionBox = Transfer::asset_quantity(
        asset,
        "1.25".parse::<Quantity>().expect("quantity"),
        destination,
    )
    .into();
    scaffold_transaction(authority_keypair, Executable::from([transfer]), |_| {})
}

fn inspect_value(tx: &SignedTransaction) -> JsonValue {
    let (_, json) = inspect_detached_transaction_scaffold(&tx.encode_versioned())
        .expect("valid detached scaffold");
    norito::json::from_slice_value(&json).expect("inspection JSON")
}

#[test]
fn inspector_binds_every_contract_call_field_and_exact_metadata() {
    let keypair = fixture_keypair(0x31);
    let tx = contract_scaffold(&keypair);
    let value = inspect_value(&tx);
    let object = value.as_object().expect("inspection object");
    assert_eq!(
        object.get("schema").and_then(JsonValue::as_str),
        Some("iroha.detached_transaction_scaffold.v1")
    );
    assert_eq!(
        object.get("authority").and_then(JsonValue::as_str),
        Some(tx.authority().to_string().as_str())
    );
    assert_eq!(
        object
            .get("payload_signing_hash_hex")
            .and_then(JsonValue::as_str),
        Some(hex::encode(iroha_crypto::HashOf::new(tx.payload()).as_ref()).as_str())
    );
    assert_eq!(
        object.get("metadata"),
        Some(&norito::json::to_value(tx.metadata()).unwrap())
    );
    let executable = object
        .get("executable")
        .and_then(JsonValue::as_object)
        .expect("typed executable");
    assert_eq!(
        executable.get("kind").and_then(JsonValue::as_str),
        Some("contract_call")
    );
    assert_eq!(
        executable.get("entrypoint").and_then(JsonValue::as_str),
        Some("pay")
    );
    let expected_code_hash = iroha_crypto::Hash::new(b"detached-contract-code").to_string();
    assert_eq!(
        executable
            .get("expected_code_hash")
            .and_then(JsonValue::as_str),
        Some(expected_code_hash.as_str())
    );
    assert_eq!(
        executable.get("arguments_b64").and_then(JsonValue::as_str),
        Some("AQID")
    );
}

#[test]
fn inspector_binds_global_and_dataspace_asset_transfer_scopes() {
    let keypair = fixture_keypair(0x32);
    for (scoped, expected_kind) in [(false, "global"), (true, "dataspace")] {
        let tx = transfer_scaffold(&keypair, scoped);
        let value = inspect_value(&tx);
        let executable = value
            .as_object()
            .and_then(|object| object.get("executable"))
            .and_then(JsonValue::as_object)
            .expect("typed transfer executable");
        assert_eq!(
            executable.get("kind").and_then(JsonValue::as_str),
            Some("asset_transfer")
        );
        assert_eq!(
            executable.get("amount").and_then(JsonValue::as_str),
            Some("1.25")
        );
        let scope = executable
            .get("asset_scope")
            .and_then(JsonValue::as_object)
            .expect("asset scope");
        assert_eq!(
            scope.get("kind").and_then(JsonValue::as_str),
            Some(expected_kind)
        );
        assert_eq!(
            scope.get("dataspace_id").and_then(JsonValue::as_u64),
            scoped.then_some(42)
        );
    }
}

#[test]
fn inspector_rejects_nonversioned_trailing_and_malformed_archives() {
    let tx = contract_scaffold(&fixture_keypair(0x33));
    assert!(inspect_detached_transaction_scaffold(&norito::codec::Encode::encode(&tx)).is_err());
    let mut trailing = tx.encode_versioned();
    trailing.push(0);
    assert!(inspect_detached_transaction_scaffold(&trailing).is_err());
    assert!(inspect_detached_transaction_scaffold(b"not norito").is_err());
    assert!(inspect_detached_transaction_scaffold(&[]).is_err());
}

#[test]
fn inspector_rejects_nonce_attachments_and_multisig_sidecars() {
    let keypair = fixture_keypair(0x34);
    let with_nonce = scaffold_transaction(
        &keypair,
        contract_scaffold(&keypair).instructions().clone(),
        |builder| {
            builder.set_nonce(NonZeroU32::new(1).unwrap());
        },
    );
    assert!(inspect_detached_transaction_scaffold(&with_nonce.encode_versioned()).is_err());

    let mut with_multisig = contract_scaffold(&keypair);
    with_multisig.set_multisig_signatures(MultisigSignatures::new(Vec::new()));
    assert!(inspect_detached_transaction_scaffold(&with_multisig.encode_versioned()).is_err());

    let authority = AccountId::new(keypair.public_key().clone());
    let contract = contract_scaffold(&keypair).instructions().clone();
    let placeholder = fixture_keypair(0xA1);
    let with_attachments = TransactionBuilder::new(
        ChainId::from("detached-bridge-test"),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(contract)
    .with_attachments(
        ProofAttachmentList::try_from(vec![ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
            VerifyingKeyId::new("halo2/ipa", "detached-scaffold-vk"),
        )])
        .expect("one attachment is a valid bounded proof list"),
    )
    .try_sign(placeholder.private_key())
    .unwrap()
    .with_authority(authority);
    assert!(inspect_detached_transaction_scaffold(&with_attachments.encode_versioned()).is_err());
}

#[test]
fn inspector_rejects_unsupported_executables_and_instruction_cardinality() {
    let keypair = fixture_keypair(0x35);
    let ivm = scaffold_transaction(
        &keypair,
        Executable::Ivm(IvmBytecode::from_compiled(vec![1, 2, 3])),
        |_| {},
    );
    assert!(inspect_detached_transaction_scaffold(&ivm.encode_versioned()).is_err());

    let one = transfer_scaffold(&keypair, false);
    let Executable::Instructions(instructions) = one.instructions() else {
        unreachable!()
    };
    let instruction = instructions.iter().next().unwrap().clone();
    let two = scaffold_transaction(
        &keypair,
        Executable::from([instruction.clone(), instruction]),
        |_| {},
    );
    assert!(inspect_detached_transaction_scaffold(&two.encode_versioned()).is_err());

    let empty = scaffold_transaction(
        &keypair,
        Executable::from(Vec::<InstructionBox>::new()),
        |_| {},
    );
    assert!(inspect_detached_transaction_scaffold(&empty.encode_versioned()).is_err());
}

struct DetachedFinalizerOutput {
    status: c_int,
    signed_ptr: *mut u8,
    signed_len: c_ulong,
    json_ptr: *mut u8,
    json_len: c_ulong,
}

fn call_detached_finalizer(
    scaffold: &[u8],
    scaffold_len: c_ulong,
    public_key: &[u8],
    public_key_len: c_ulong,
    signature: &[u8],
    signature_len: c_ulong,
) -> DetachedFinalizerOutput {
    let mut signed_ptr = ptr::dangling_mut::<u8>();
    let mut signed_len = 99;
    let mut json_ptr = ptr::dangling_mut::<u8>();
    let mut json_len = 99;
    let status = unsafe {
        connect_norito_detached_transaction_scaffold_finalize_ed25519_v1(
            scaffold.as_ptr(),
            scaffold_len,
            public_key.as_ptr(),
            public_key_len,
            signature.as_ptr(),
            signature_len,
            &mut signed_ptr,
            &mut signed_len,
            &mut json_ptr,
            &mut json_len,
        )
    };
    DetachedFinalizerOutput {
        status,
        signed_ptr,
        signed_len,
        json_ptr,
        json_len,
    }
}

fn assert_detached_finalization_rejected(output: DetachedFinalizerOutput) -> c_int {
    assert_ne!(output.status, 0);
    assert!(output.signed_ptr.is_null());
    assert_eq!(output.signed_len, 0);
    assert!(output.json_ptr.is_null());
    assert_eq!(output.json_len, 0);
    output.status
}

#[test]
fn finalizer_binds_key_verifies_signature_and_emits_versioned_transaction() {
    let keypair = fixture_keypair(0x36);
    let scaffold = contract_scaffold(&keypair);
    let scaffold_bytes = scaffold.encode_versioned();
    let signing_hash = iroha_crypto::HashOf::new(scaffold.payload());
    let signature = Signature::try_new(keypair.private_key(), signing_hash.as_ref())
        .expect("detached signature");
    let public_key = keypair.public_key().to_bytes().1;
    let output = call_detached_finalizer(
        &scaffold_bytes,
        scaffold_bytes.len() as c_ulong,
        public_key,
        public_key.len() as c_ulong,
        signature.payload(),
        signature.payload().len() as c_ulong,
    );
    assert_eq!(output.status, 0);
    let signed_bytes =
        unsafe { slice::from_raw_parts(output.signed_ptr, output.signed_len as usize) }.to_vec();
    let json = unsafe { slice::from_raw_parts(output.json_ptr, output.json_len as usize) }.to_vec();
    connect_norito_free(output.signed_ptr);
    connect_norito_free(output.json_ptr);
    let signed =
        SignedTransaction::decode_all_versioned(&signed_bytes).expect("versioned signed tx");
    signed.verify_signature().expect("verified final signature");
    assert_eq!(signed.authority(), scaffold.authority());
    assert_eq!(signed.payload(), scaffold.payload());
    let value = norito::json::from_slice_value(&json).expect("finalization JSON");
    assert_eq!(
        value
            .as_object()
            .and_then(|object| object.get("transaction_hash_hex"))
            .and_then(JsonValue::as_str),
        Some(hex::encode(signed.hash().as_ref()).as_str())
    );
}

#[test]
fn finalizer_rejects_wrong_key_tampering_and_malformed_signature_without_outputs() {
    let keypair = fixture_keypair(0x37);
    let wrong = fixture_keypair(0x38);
    let scaffold = contract_scaffold(&keypair);
    let scaffold_bytes = scaffold.encode_versioned();
    let signing_hash = iroha_crypto::HashOf::new(scaffold.payload());
    let mut signature = Signature::try_new(keypair.private_key(), signing_hash.as_ref())
        .unwrap()
        .payload()
        .to_vec();

    let invoke = |public_key: &[u8], signature: &[u8]| {
        assert_detached_finalization_rejected(call_detached_finalizer(
            &scaffold_bytes,
            scaffold_bytes.len() as c_ulong,
            public_key,
            public_key.len() as c_ulong,
            signature,
            signature.len() as c_ulong,
        ));
    };

    invoke(wrong.public_key().to_bytes().1, &signature);
    signature[17] ^= 0x80;
    invoke(keypair.public_key().to_bytes().1, &signature);
    invoke(keypair.public_key().to_bytes().1, &[1; 63]);
    invoke(keypair.public_key().to_bytes().1, &[0; 64]);
}

#[test]
fn canonical_json_is_sorted_compact_and_permutation_invariant() {
    fn canonicalize(input: &[u8]) -> (Vec<u8>, [u8; 32]) {
        let mut out_ptr = ptr::null_mut();
        let mut out_len = 0;
        let mut hash = [0_u8; 32];
        let status = unsafe {
            connect_norito_canonical_json_blake3_v1(
                input.as_ptr(),
                input.len() as c_ulong,
                &mut out_ptr,
                &mut out_len,
                hash.as_mut_ptr(),
                hash.len() as c_ulong,
            )
        };
        assert_eq!(status, 0);
        let output = if out_ptr.is_null() {
            Vec::new()
        } else {
            unsafe { slice::from_raw_parts(out_ptr, out_len as usize) }.to_vec()
        };
        connect_norito_free(out_ptr);
        (output, hash)
    }

    let first = canonicalize(br#"{ "z": [3,2,1], "a": {"y":true,"x":null} }"#);
    let second = canonicalize(br#"{"a":{"x":null,"y":true},"z":[3,2,1]}"#);
    assert_eq!(first, second);
    assert_eq!(first.0, br#"{"a":{"x":null,"y":true},"z":[3,2,1]}"#);
    assert_eq!(first.1, *blake3_hash(&first.0).as_bytes());

    let empty = canonicalize(&[]);
    assert!(empty.0.is_empty());
    assert_eq!(empty.1, *blake3_hash(&[]).as_bytes());
}

#[test]
fn canonical_json_rejects_duplicates_trailing_invalid_utf8_and_bad_hash_buffer() {
    for hostile in [
        br#"{"a":1,"a":2}"#.as_slice(),
        br#"{"outer":{"a":1,"a":2}}"#.as_slice(),
        br#"{"a":1} true"#.as_slice(),
        br#"{"a":01}"#.as_slice(),
        br#"{"a":NaN}"#.as_slice(),
        br#"{"a":Infinity}"#.as_slice(),
        b"{\"a\":\"\x00\"}".as_slice(),
        &[0xFF, 0xFE][..],
    ] {
        let mut out_ptr = ptr::dangling_mut::<u8>();
        let mut out_len = 99;
        let mut hash = [0xA5_u8; 32];
        let status = unsafe {
            connect_norito_canonical_json_blake3_v1(
                hostile.as_ptr(),
                hostile.len() as c_ulong,
                &mut out_ptr,
                &mut out_len,
                hash.as_mut_ptr(),
                hash.len() as c_ulong,
            )
        };
        assert_eq!(status, ERR_CANONICAL_JSON);
        assert!(out_ptr.is_null());
        assert_eq!(out_len, 0);
        assert_eq!(hash, [0; 32]);
    }

    let mut out_ptr = ptr::null_mut();
    let mut out_len = 0;
    let mut short_hash = [0_u8; 31];
    let status = unsafe {
        connect_norito_canonical_json_blake3_v1(
            b"null".as_ptr(),
            4,
            &mut out_ptr,
            &mut out_len,
            short_hash.as_mut_ptr(),
            short_hash.len() as c_ulong,
        )
    };
    assert_eq!(status, ERR_HASH_OUT_LEN);
    assert!(out_ptr.is_null());
    assert_eq!(out_len, 0);
}

#[test]
fn inspector_ffi_rejects_null_and_oversized_inputs_and_clears_outputs() {
    let tx = contract_scaffold(&fixture_keypair(0x39)).encode_versioned();

    for (input, length, expected_status) in [
        (ptr::null(), 0, ERR_DETACHED_TRANSACTION_SCAFFOLD),
        (tx.as_ptr(), c_ulong::MAX, ERR_DETACHED_TRANSACTION_SCAFFOLD),
    ] {
        let mut out_ptr = ptr::dangling_mut::<u8>();
        let mut out_len = 99;
        let status = unsafe {
            connect_norito_detached_transaction_scaffold_inspect_v1(
                input,
                length,
                &mut out_ptr,
                &mut out_len,
            )
        };
        assert_eq!(status, expected_status);
        assert!(out_ptr.is_null());
        assert_eq!(out_len, 0);
    }

    let mut out_len = 99;
    let status = unsafe {
        connect_norito_detached_transaction_scaffold_inspect_v1(
            tx.as_ptr(),
            tx.len() as c_ulong,
            ptr::null_mut(),
            &mut out_len,
        )
    };
    assert_eq!(status, ERR_NULL_PTR);
    assert_eq!(out_len, 0);
}

#[test]
fn finalizer_ffi_rejects_invalid_lengths_and_null_outputs_without_stale_state() {
    let keypair = fixture_keypair(0x3A);
    let scaffold = contract_scaffold(&keypair);
    let scaffold_bytes = scaffold.encode_versioned();
    let signing_hash = iroha_crypto::HashOf::new(scaffold.payload());
    let signature = Signature::try_new(keypair.private_key(), signing_hash.as_ref()).unwrap();
    let public_key = keypair.public_key().to_bytes().1;

    let invoke = |tx_len: c_ulong, public_key_len: c_ulong, signature_len: c_ulong| {
        assert_detached_finalization_rejected(call_detached_finalizer(
            &scaffold_bytes,
            tx_len,
            public_key,
            public_key_len,
            signature.payload(),
            signature_len,
        ))
    };

    assert_eq!(
        invoke(c_ulong::MAX, public_key.len() as c_ulong, 64),
        ERR_DETACHED_TRANSACTION_SCAFFOLD
    );
    assert_eq!(
        invoke(scaffold_bytes.len() as c_ulong, 31, 64),
        ERR_DETACHED_TRANSACTION_SIGNATURE
    );
    assert_eq!(
        invoke(scaffold_bytes.len() as c_ulong, 32, 65),
        ERR_DETACHED_TRANSACTION_SIGNATURE
    );

    let mut signed_len = 99;
    let mut json_ptr = ptr::dangling_mut::<u8>();
    let mut json_len = 99;
    let status = unsafe {
        connect_norito_detached_transaction_scaffold_finalize_ed25519_v1(
            scaffold_bytes.as_ptr(),
            scaffold_bytes.len() as c_ulong,
            public_key.as_ptr(),
            public_key.len() as c_ulong,
            signature.payload().as_ptr(),
            signature.payload().len() as c_ulong,
            ptr::null_mut(),
            &mut signed_len,
            &mut json_ptr,
            &mut json_len,
        )
    };
    assert_eq!(status, ERR_NULL_PTR);
    assert_eq!(signed_len, 0);
    assert!(json_ptr.is_null());
    assert_eq!(json_len, 0);
}

#[test]
fn canonical_json_ffi_rejects_null_and_oversized_inputs_without_hash_state() {
    for (input, length, expected_status) in [
        (ptr::null(), 1, ERR_NULL_PTR),
        (b"null".as_ptr(), c_ulong::MAX, ERR_CANONICAL_JSON),
    ] {
        let mut out_ptr = ptr::dangling_mut::<u8>();
        let mut out_len = 99;
        let mut hash = [0xA5_u8; 32];
        let status = unsafe {
            connect_norito_canonical_json_blake3_v1(
                input,
                length,
                &mut out_ptr,
                &mut out_len,
                hash.as_mut_ptr(),
                hash.len() as c_ulong,
            )
        };
        assert_eq!(status, expected_status);
        assert!(out_ptr.is_null());
        assert_eq!(out_len, 0);
        assert_eq!(hash, [0; 32]);
    }
}
