/// Generates Norito-encoded fixtures for Kotlin SDK parity tests.
///
/// Each subcommand outputs the wire payload hex on the first line,
/// followed by input parameters the Kotlin encoder needs.
///
/// When the Rust data model changes, this binary produces different
/// bytes, causing the Kotlin parity tests to fail until the
/// corresponding encoder is updated.
use std::env;

use iroha_crypto::{Hash, PublicKey, default_bfv_programmed_hidden_program, sha256};
use iroha_crypto::{RamLfeBackend, RamLfeVerificationMode};
use iroha_data_model::account::{AccountId, NewAccount, OpaqueAccountId};
use iroha_data_model::asset::{AssetBalanceScope, AssetDefinitionId, AssetId};
use iroha_data_model::domain::DomainId;
use iroha_data_model::identifier::{
    IdentifierPolicyId, IdentifierResolutionReceipt, IdentifierResolutionReceiptPayload,
};
use iroha_data_model::isi::identifier::ClaimIdentifier;
use iroha_data_model::isi::offline::RegisterOfflineDeviceAttestation;
use iroha_data_model::isi::register::{Register, RegisterBox};
use iroha_data_model::isi::transfer::{Transfer, TransferBox};
use iroha_data_model::name::Name;
use iroha_data_model::nexus::{DataSpaceId, UniversalAccountId};
use iroha_data_model::offline::{
    KagemushaDevicePublicKeyV2, OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_ASSERTION_KEY_ALGORITHM,
    OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_ASSERTION_SCHEME,
    OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_PLATFORM, OfflineAndroidKeyMintChallenge,
    OfflineDeviceAttestationRegistration,
};
use iroha_data_model::prelude::Quantity;
use iroha_data_model::ram_lfe::{
    RamLfeExecutionReceiptPayload, RamLfeOutputOpening, RamLfeOutputOpeningPayload,
    RamLfeProgramId, RamLfeReceiptAttestation,
};

/// Well-known public key shared with the Kotlin parity tests.
const PARITY_PUBLIC_KEY: &str =
    "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03";

fn parity_account_id() -> AccountId {
    let pk: PublicKey = PARITY_PUBLIC_KEY.parse().expect("parse public key");
    AccountId::new(pk)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 2 {
        eprintln!(
            "Usage: {} <register-account|transfer-asset|transfer-asset-scoped|claim-identifier|hidden-ram-fhe-program|offline-device-attestation|kagemusha-device-authority-v2>",
            args[0]
        );
        std::process::exit(1);
    }
    match args[1].as_str() {
        "register-account" => emit_register_account(),
        "transfer-asset" => emit_transfer_asset(),
        "transfer-asset-scoped" => emit_transfer_asset_scoped(),
        "claim-identifier" => emit_claim_identifier(),
        "hidden-ram-fhe-program" => emit_hidden_ram_fhe_program(),
        "offline-device-attestation" => emit_offline_device_attestation(),
        "kagemusha-device-authority-v2" => emit_kagemusha_device_authority_v2(),
        other => {
            eprintln!("Unknown fixture: {other}");
            std::process::exit(1);
        }
    }
}

fn emit_kagemusha_device_authority_v2() {
    use iroha_data_model::{
        ChainId,
        offline::{
            KagemushaDeviceSignatureV2, KagemushaReceiverAcknowledgementPayloadV2,
            KagemushaReceiverAcknowledgementV2, KagemushaRecipientPaymentRequestSigningPayloadV2,
            KagemushaRecipientPaymentRequestV2, KagemushaRequestAuthorizationV2,
            KagemushaScaledAmountV2, KagemushaSpendableNoteDescriptorV2,
            kagemusha_receiver_key_reference_v2,
        },
    };
    use p256::ecdsa::{Signature as P256Signature, SigningKey, signature::Signer};

    fn sign(key: &SigningKey, message: &[u8]) -> KagemushaDeviceSignatureV2 {
        let signature: P256Signature = key.sign(message);
        let signature = signature.normalize_s().unwrap_or(signature);
        KagemushaDeviceSignatureV2::from_raw_bytes(signature.to_bytes().as_slice())
            .expect("canonical low-S P-256 signature")
    }

    let chain_id = ChainId::from("pk-cbdc-mainnet");
    let asset = AssetDefinitionId::new(
        DomainId::try_new("sbp", "universal").expect("asset domain"),
        "pkr".parse().expect("asset name"),
    );
    let account_id = parity_account_id();
    let signing_key = SigningKey::from_bytes((&[0xA6; 32]).into()).expect("P-256 fixture scalar");
    let device_public_key = KagemushaDevicePublicKeyV2::from_sec1_bytes(
        signing_key
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes(),
    )
    .expect("canonical P-256 fixture key");
    let receiver_key_reference =
        kagemusha_receiver_key_reference_v2(&device_public_key).expect("receiver key reference");
    let amount = KagemushaScaledAmountV2::new(50_000_000, 9).expect("fixture amount");
    let recipient_output = KagemushaSpendableNoteDescriptorV2 {
        chain_id: chain_id.clone(),
        asset: asset.clone(),
        note_commitment: [0x31; 32],
        spend_nullifier: [0x32; 32],
        amount,
    };
    let request_payload = KagemushaRecipientPaymentRequestSigningPayloadV2 {
        chain_id: chain_id.clone(),
        asset: asset.clone(),
        amount,
        recipient: account_id.clone(),
        recipient_key_reference: receiver_key_reference,
        receiver_device_id: "iphone17promax-production-secure-enclave".to_owned(),
        receiver_public_key: device_public_key,
        request_id: [0x33; 32],
        issued_at_ms: 1_700_000_000_000,
        expires_at_ms: 1_700_000_300_000,
        recipient_output,
        sender_output_prover_material: vec![0x36, 0x37, 0x38],
    };
    let request_signing_bytes = request_payload
        .signing_bytes()
        .expect("request signing bytes");
    let request_signature = sign(&signing_key, &request_signing_bytes);
    let request = KagemushaRecipientPaymentRequestV2::from_signed_payload(
        request_payload.clone(),
        request_signature,
    )
    .expect("valid signed request");

    let placeholder_signature = KagemushaDeviceSignatureV2::from_raw_bytes(&{
        let mut raw = [0_u8; 64];
        raw[31] = 1;
        raw[63] = 1;
        raw
    })
    .expect("valid placeholder signature");
    let mut authorization = KagemushaRequestAuthorizationV2 {
        authority: account_id.clone(),
        device_id: "iphone17promax-production-secure-enclave".to_owned(),
        registration_id: [0x41; 32],
        device_public_key,
        operation_id: [0x42; 32],
        issued_at_ms: 1_700_000_000_000,
        expires_at_ms: 1_700_000_060_000,
        nonce: [0x43; 32],
        payload_digest: [0x44; 32],
        signature: placeholder_signature,
    };
    let authorization_signing_bytes = authorization
        .signing_bytes()
        .expect("authorization signing bytes");
    authorization.signature = sign(&signing_key, &authorization_signing_bytes);
    authorization
        .validate_for_payload([0x44; 32])
        .expect("valid signed authorization");

    let acknowledgement_payload = KagemushaReceiverAcknowledgementPayloadV2 {
        operation_id: [0x51; 32],
        recipient_request_digest: [0x52; 32],
        payment_bundle_digest: [0x53; 32],
        recipient_commitment: [0x54; 32],
        accepted_at_ms: 1_700_000_000_123,
        receiver_device_id: "iphone17promax-production-secure-enclave".to_owned(),
        receiver_key_reference,
        receiver_public_key: device_public_key,
    };
    acknowledgement_payload
        .validate_public_binding()
        .expect("valid acknowledgement payload");
    let acknowledgement_signing_bytes = acknowledgement_payload
        .signing_bytes()
        .expect("acknowledgement signing bytes");
    let acknowledgement_signature = sign(&signing_key, &acknowledgement_signing_bytes);
    acknowledgement_signature
        .verify(&device_public_key, &acknowledgement_signing_bytes)
        .expect("valid acknowledgement signature");
    let acknowledgement = KagemushaReceiverAcknowledgementV2 {
        payload: acknowledgement_payload.clone(),
        signature: acknowledgement_signature,
    };

    println!("{}", hex::encode(device_public_key.as_sec1_bytes()));
    println!("{}", hex::encode(receiver_key_reference));
    println!(
        "{}",
        hex::encode(norito::to_bytes(&request_payload).expect("request payload archive"))
    );
    println!("{}", hex::encode(&request_signing_bytes));
    println!("{}", hex::encode(request_signature.as_raw_bytes()));
    println!(
        "{}",
        hex::encode(norito::to_bytes(&request).expect("request archive"))
    );
    println!("{}", hex::encode(&authorization_signing_bytes));
    println!("{}", hex::encode(authorization.signature.as_raw_bytes()));
    println!(
        "{}",
        hex::encode(norito::to_bytes(&authorization).expect("authorization archive"))
    );
    println!(
        "{}",
        hex::encode(
            norito::to_bytes(&acknowledgement_payload).expect("acknowledgement payload archive")
        )
    );
    println!("{}", hex::encode(&acknowledgement_signing_bytes));
    println!("{}", hex::encode(acknowledgement_signature.as_raw_bytes()));
    println!(
        "{}",
        hex::encode(norito::to_bytes(&acknowledgement).expect("acknowledgement archive"))
    );
    println!("{chain_id}");
    println!("{asset}");
    println!("{account_id}");
}

fn emit_offline_device_attestation() {
    // Synthetic unit-test bytes only. This fixture proves canonical wire parity and is not
    // physical-device attestation or release evidence.
    const P256_GENERATOR: &str = concat!(
        "04",
        "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
        "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
    );
    let account_id = parity_account_id();
    let assertion_public_key = hex::decode(P256_GENERATOR).expect("P-256 generator hex");
    let signing_certificate_sha256 = sha256(b"abi19-unit-test-signing-certificate").to_vec();
    let public_key = KagemushaDevicePublicKeyV2::from_sec1_bytes(&assertion_public_key)
        .expect("canonical P-256 device authority");
    let recent_block_hash = Hash::new(b"abi19-unit-test-block");
    let challenge = OfflineAndroidKeyMintChallenge {
        version: 1,
        device_id: "abi19-android-unit-test-device".to_owned(),
        account_id: account_id.clone(),
        asset_definition_id: None,
        ios_team_id: None,
        ios_bundle_id: None,
        ios_environment: None,
        android_package_name: Some("org.hyperledger.iroha.abi19.fixture".to_owned()),
        android_signing_certificate_sha256: Some(signing_certificate_sha256.clone()),
        public_key,
        assertion_scheme: OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_ASSERTION_SCHEME.to_owned(),
        assertion_key_algorithm: OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_ASSERTION_KEY_ALGORITHM
            .to_owned(),
        assertion_usage_count_limit: Some(1),
        one_use: true,
        recent_block_height: 42,
        recent_block_hash,
        expires_at_ms: 2_000_000_000_000,
    };
    let challenge_hash = challenge
        .canonical_challenge_hash()
        .expect("encode Android KeyMint challenge");
    let attestation_report = b"abi19-unit-test-not-physical-attestation-evidence".to_vec();
    let attestation_report_hash = Hash::new(&attestation_report);
    let mut evidence = b"offline-device-attestation-evidence-v1".to_vec();
    evidence.extend_from_slice(attestation_report_hash.as_ref());
    let evidence_hash = Hash::new(&evidence);
    let registration = OfflineDeviceAttestationRegistration {
        version: 1,
        platform: OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_PLATFORM.to_owned(),
        key_id: hex::encode(sha256(&assertion_public_key)),
        device_id: challenge.device_id,
        account_id: account_id.clone(),
        asset_definition_id: None,
        ios_team_id: None,
        ios_bundle_id: None,
        ios_environment: None,
        android_package_name: challenge.android_package_name,
        android_signing_certificate_sha256: Some(signing_certificate_sha256),
        public_key,
        assertion_scheme: challenge.assertion_scheme,
        assertion_key_algorithm: challenge.assertion_key_algorithm,
        assertion_public_key,
        assertion_usage_count_limit: Some(1),
        one_use: true,
        challenge_hash,
        attestation_report_hash,
        attestation_report,
        evidence_hash,
        evidence,
        recent_block_height: 42,
        recent_block_hash,
        expires_at_ms: 2_000_000_000_000,
    };
    let registration_archive = norito::to_bytes(&registration).expect("encode registration");
    let registration_id = Hash::new(&registration_archive);
    let instruction_archive =
        norito::to_bytes(&RegisterOfflineDeviceAttestation::new(registration))
            .expect("encode registration instruction");

    println!("{}", hex::encode(registration_archive));
    println!("{}", hex::encode(instruction_archive));
    println!("{}", hex::encode(challenge_hash.as_ref()));
    println!("{account_id}");
    println!("{}", hex::encode(registration_id.as_ref()));
}

fn emit_hidden_ram_fhe_program() {
    let program = default_bfv_programmed_hidden_program();
    let encoded = norito::to_bytes(&program).expect("encode HiddenRamFheProgram");
    println!("{}", hex::encode(encoded));
}

fn emit_register_account() {
    let account_id = parity_account_id();
    let new_account = NewAccount::new(account_id);
    let register_box = RegisterBox::Account(Register::account(new_account));
    let encoded = norito::to_bytes(&register_box).expect("encode RegisterBox");
    println!("{}", hex::encode(encoded));
}

fn emit_transfer_asset() {
    let account_id = parity_account_id();
    let domain = DomainId::try_new("wonderland", "universal").expect("domain id");
    let name: Name = "rose".parse().unwrap();
    let asset_def_id = AssetDefinitionId::new(domain, name);
    let asset_id = AssetId::new(asset_def_id.clone(), account_id.clone());
    let amount = Quantity::from(100_u64);
    let destination = account_id.clone();

    let transfer = Transfer::asset_quantity(asset_id, amount, destination);
    let transfer_box: TransferBox = transfer.into();
    let encoded = norito::to_bytes(&transfer_box).expect("encode TransferBox");

    // Line 1: wire payload hex
    println!("{}", hex::encode(encoded));
    // Line 2: asset ID string (<base58-def>#<i105-account>)
    println!("{}#{}", asset_def_id, account_id);
    // Line 3: amount
    println!("100");
    // Line 4: destination account I105
    println!("{}", account_id);
}

fn emit_transfer_asset_scoped() {
    let account_id = parity_account_id();
    let domain = DomainId::try_new("wonderland", "universal").expect("domain id");
    let name: Name = "rose".parse().unwrap();
    let asset_def_id = AssetDefinitionId::new(domain, name);
    let asset_id = AssetId::with_scope(
        asset_def_id.clone(),
        account_id.clone(),
        AssetBalanceScope::Dataspace(DataSpaceId::new(42)),
    );
    let amount = Quantity::from(100_u64);
    let destination = account_id.clone();

    let transfer = Transfer::asset_quantity(asset_id, amount, destination);
    let transfer_box: TransferBox = transfer.into();
    let encoded = norito::to_bytes(&transfer_box).expect("encode scoped TransferBox");

    println!("{}", hex::encode(encoded));
    println!("{}#{}#dataspace:42", asset_def_id, account_id);
    println!("100");
    println!("{}", account_id);
}

fn emit_claim_identifier() {
    let account_id = parity_account_id();
    let policy_id = IdentifierPolicyId::new("phone".parse().unwrap(), "e164".parse().unwrap());
    let program_id: RamLfeProgramId = "parity_test".parse().unwrap();
    let dummy_hash = iroha_crypto::Hash::new([0xAB; 32]);
    let execution = RamLfeExecutionReceiptPayload {
        program_id: program_id.clone(),
        program_digest: dummy_hash,
        backend: RamLfeBackend::HkdfSha3_512PrfV1,
        verification_mode: RamLfeVerificationMode::Signed,
        input_ciphertext_hash: dummy_hash,
        output_ciphertext_hash: dummy_hash,
        parameter_digest: dummy_hash,
        evaluation_key_digest: dummy_hash,
        output_hash: dummy_hash,
        associated_data_hash: dummy_hash,
        executed_at_ms: 1_735_000_000_000,
        expires_at_ms: None,
    };
    let opaque_id = OpaqueAccountId::from_hash(dummy_hash);
    let uaid = UniversalAccountId::from_hash(dummy_hash);
    // Deterministic signature bytes (64 bytes of 0xCD).
    let signature_bytes = [0xCD_u8; 64];

    let receipt_payload = IdentifierResolutionReceiptPayload {
        policy_id,
        execution,
        opening: RamLfeOutputOpening {
            payload: RamLfeOutputOpeningPayload {
                program_id,
                input_ciphertext_hash: dummy_hash,
                output_ciphertext_hash: dummy_hash,
                parameter_digest: dummy_hash,
                evaluation_key_digest: dummy_hash,
                opened_output_hash: dummy_hash,
                opened_at_ms: 1_735_000_000_000,
                expires_at_ms: None,
            },
            signature: iroha_crypto::Signature::try_from_bytes(&signature_bytes)
                .expect("Kotlin fixture opening signature is non-empty and nonzero"),
        },
        opaque_id,
        receipt_hash: dummy_hash,
        uaid,
        account_id: account_id.clone(),
    };
    let signature = iroha_crypto::Signature::try_from_bytes(&signature_bytes)
        .expect("Kotlin fixture receipt signature is non-empty and nonzero");

    let receipt = IdentifierResolutionReceipt {
        payload: receipt_payload,
        attestation: RamLfeReceiptAttestation::Signed(signature),
    };

    let claim = ClaimIdentifier {
        account: account_id.clone(),
        receipt,
    };
    let encoded = norito::to_bytes(&claim).expect("encode ClaimIdentifier");

    // Line 1: full wire payload hex
    println!("{}", hex::encode(encoded));
    // Line 2: account I105
    println!("{}", account_id);
    // Line 3: signature bytes hex
    println!("{}", hex::encode(signature_bytes));
    // Line 4: canonical hash hex used by receipt fields
    println!("{}", hex::encode(&dummy_hash.as_ref()[..]));
}
