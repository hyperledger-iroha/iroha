//! Generate the native golden for the bounded browser transfer codec contract.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::{
        AccountId, MultisigMember, MultisigPolicy,
        address::{AccountAddress, ChainDiscriminantGuard},
    },
    asset::id::AssetId,
    isi::{CustomInstruction, InstructionBox, Transfer},
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::json::Json;
use iroha_primitives::numeric::Quantity;
use std::{num::NonZeroU32, time::Duration};

fn main() {
    let _prefix = ChainDiscriminantGuard::enter(753);
    let network: NetworkId =
        "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
            .parse()
            .expect("network");
    let account = |seed| {
        let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let id = AccountId::new(pair.public_key().clone());
        let address = AccountAddress::from_account_id(&id).expect("native account");
        let literal = address.to_i105_for_discriminant(753).expect("native I105");
        let key = hex::encode(pair.public_key().to_bytes().1);
        let canonical = address.canonical_hex().expect("native canonical account");
        (id, literal, key, canonical)
    };
    let (authority, authority_id, authority_key, authority_hex) = account(1);
    let (destination, destination_id, destination_key, destination_hex) = account(12);
    let source_id = format!("62Fk4FPcMuLvW5QjDGNF2a4jAmjM#{authority_id}");
    let source: AssetId = source_id.parse().expect("native asset holding");
    let instruction = InstructionBox::from(Transfer::asset_quantity(
        source.clone(),
        "1.25".parse::<Quantity>().expect("quantity"),
        destination.clone(),
    ));
    let members = [1, 12]
        .into_iter()
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            MultisigMember::new(key.public_key().clone(), 1).expect("member")
        })
        .collect();
    let multisig = AccountId::new_multisig(MultisigPolicy::new(2, members).expect("multisig"));
    let multisig_address = AccountAddress::from_account_id(&multisig).expect("multisig address");
    let account_record = format!(
        "{{\"account_id\":{},\"public_key_hex\":null,\"canonical_hex\":{},\"account_archive_b64\":{}}}",
        norito::json::to_json(
            &multisig_address
                .to_i105_for_discriminant(753)
                .expect("I105")
        )
        .expect("literal"),
        norito::json::to_json(&multisig_address.canonical_hex().expect("canonical")).expect("hex"),
        norito::json::to_json(&STANDARD.encode(norito::codec::Encode::encode(&multisig)))
            .expect("archive")
    );
    let instruction_json = format!(
        "{{\"Transfer\":{{\"Asset\":{{\"source\":{},\"object\":\"1.25\",\"destination\":{}}}}}}}",
        norito::json::to_json(&source_id).expect("source"),
        norito::json::to_json(&destination_id).expect("destination")
    );
    let extra_fixture = format!(
        "{{\"multisig\":{account_record},\"instruction\":{instruction_json},\"instruction_frame_b64\":{}}}\n",
        norito::json::to_json(
            &STANDARD.encode(norito::encode_canonical(&instruction).expect("frame"))
        )
        .expect("base64")
    );
    std::fs::write(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/browser_accounts_instructions_codec_v1.json"),
        extra_fixture,
    )
    .expect("write accounts and instructions golden");
    let sponsored = std::env::args().any(|arg| arg == "--sponsor");
    let fee_text = if sponsored {
        format!(
            r#"{{"payer":"sponsor","value":{{"program_id":{{"sponsor":{},"name":"cbsi_web"}},"program_revision":1,"charge_limits":[],"gas_limit":null}}}}"#,
            norito::json::to_json(&destination_id).expect("sponsor")
        )
    } else {
        r#"{"payer":"authority","value":{"charge_limits":[],"gas_limit":null}}"#.to_owned()
    };
    let fee: FeePaymentIntent = norito::json::from_str(&fee_text).expect("fee");
    let metadata_text = r#"{"memo":"browser","nested":[true,null,{"order":2}]}"#;
    let metadata: Metadata = norito::json::from_str(metadata_text).expect("metadata");
    let mut builder = TransactionBuilder::new(network, authority, fee)
        .with_instructions::<InstructionBox>([Transfer::asset_quantity(
            source,
            "1.25".parse::<Quantity>().expect("quantity"),
            destination,
        )
        .into()])
        .with_metadata(metadata);
    builder.set_creation_time(Duration::from_millis(1_700_000_000_000));
    builder.set_ttl(Duration::from_millis(5_000));
    builder.set_nonce(NonZeroU32::new(42).expect("nonce"));
    let builder = TransactionBuilder::from_payload(builder.into_payload().expect("valid payload"))
        .expect("native builder");
    let input_account = |id: &str, key: &str| {
        format!(
            "{{\"account_id\":{},\"public_key_hex\":{}}}",
            norito::json::to_json(id).expect("literal"),
            norito::json::to_json(key).expect("key")
        )
    };
    let output_account = |id: &str, key: &str, canonical: &str| {
        format!(
            "{{\"account_id\":{},\"public_key_hex\":{},\"canonical_hex\":{},\"account_archive_b64\":{}}}",
            norito::json::to_json(id).expect("literal"),
            norito::json::to_json(key).expect("key"),
            norito::json::to_json(canonical).expect("canonical"),
            norito::json::to_json(
                &STANDARD.encode(norito::codec::Encode::encode(
                    &AccountAddress::parse_encoded(id, Some(753))
                        .expect("native account")
                        .to_account_id()
                        .expect("id")
                ))
            )
            .expect("archive")
        )
    };
    let sponsor_input = if sponsored {
        input_account(&destination_id, &destination_key)
    } else {
        "null".into()
    };
    let sponsor_output = if sponsored {
        output_account(&destination_id, &destination_key, &destination_hex)
    } else {
        "null".into()
    };
    let network_text = norito::json::to_json(&network).expect("network JSON");
    let request = format!(
        "{{\"network_id\":{network_text},\"network_prefix\":753,\"authority\":{},\"destination\":{},\"sponsor\":{sponsor_input},\"source_asset_holding_id\":{},\"quantity\":\"1.25\",\"fee_payment\":{fee_text},\"metadata\":{metadata_text},\"creation_time_ms\":1700000000000,\"ttl_ms\":5000,\"nonce\":42}}",
        input_account(&authority_id, &authority_key),
        input_account(&destination_id, &destination_key),
        norito::json::to_json(&source_id).expect("source")
    );
    let response = format!(
        "{{\"schema\":\"iroha.browser_transfer_codec.v1\",\"submitted\":false,\"network_id\":{network_text},\"network_prefix\":753,\"authority\":{},\"destination\":{},\"sponsor\":{sponsor_output},\"payload_b64\":{},\"payload_hash_hex\":{}}}",
        output_account(&authority_id, &authority_key, &authority_hex),
        output_account(&destination_id, &destination_key, &destination_hex),
        norito::json::to_json(&STANDARD.encode(builder.encode_payload())).expect("base64"),
        norito::json::to_json(&hex::encode(builder.payload_hash_bytes())).expect("hash")
    );
    let fixture = format!("{{\"request\":{request},\"response\":{response}}}\n");
    let filename = if sponsored {
        "browser_transfer_sponsor_codec_v1.json"
    } else {
        "browser_transfer_codec_v1.json"
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/norito_rpc")
        .join(filename);
    std::fs::write(path, fixture).expect("write native golden");

    // Deterministic test key only. Emit the complete native V1 wire for SDK
    // signature verification and crash/restart journals, never release custody.
    let signing_key = KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519);
    // An actual browser approval draft exercises the native default lifetime,
    // exact custom request encoding, and sponsor selection before local signing.
    let approval_text = format!(
        "{{\"Approve\":{{\"account\":{},\"instructions_hash\":{}}}}}",
        norito::json::to_json(
            &multisig_address
                .to_i105_for_discriminant(753)
                .expect("multisig literal")
        )
        .expect("literal"),
        norito::json::to_json(&hex::encode(iroha_crypto::Hash::new([1]).as_ref())).expect("hash")
    );
    let approval: Json = approval_text.parse().expect("approval JSON");
    let approval_fee_text = format!(
        "{{\"payer\":\"sponsor\",\"value\":{{\"program_id\":{{\"sponsor\":{},\"name\":\"cbsi_web\"}},\"program_revision\":1,\"charge_limits\":[],\"gas_limit\":null}}}}",
        norito::json::to_json(&destination_id).expect("sponsor")
    );
    let mut approval_builder = TransactionBuilder::new(
        network,
        AccountId::new(signing_key.public_key().clone()),
        norito::json::from_str::<FeePaymentIntent>(&approval_fee_text).expect("approval fee"),
    )
    .with_instructions([CustomInstruction::new(approval)]);
    approval_builder.set_creation_time(Duration::from_millis(1_700_000_000_000));
    let approval_payload = STANDARD.encode(approval_builder.encode_payload());
    let approval_hash = hex::encode(approval_builder.payload_hash_bytes());
    let approval_signed = approval_builder.sign(signing_key.private_key());
    std::fs::write(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/norito_rpc/browser_signed_multisig_approve_v1.json"),
        format!("{{\"schema\":\"iroha.browser_signed_multisig_approve_fixture.v1\",\"test_only\":true,\"network_id\":{network_text},\"network_prefix\":753,\"creation_time_ms\":1700000000000,\"ttl_ms\":100000,\"approve_payload\":{approval_text},\"fee_payment\":{approval_fee_text},\"payload_b64\":{},\"payload_hash_hex\":{},\"signature_b64\":{},\"signed_wire_b64\":{},\"transaction_hash_hex\":{}}}\n",
            norito::json::to_json(&approval_payload).expect("payload"),norito::json::to_json(&approval_hash).expect("hash"),
            norito::json::to_json(&STANDARD.encode(approval_signed.signature().payload().payload())).expect("signature"),
            norito::json::to_json(&STANDARD.encode(approval_signed.encode_wire_v1().expect("wire"))).expect("wire base64"),
            norito::json::to_json(&approval_signed.hash_as_entrypoint().to_string()).expect("entrypoint"))).expect("write approval fixture");
    let payload_hash = hex::encode(builder.payload_hash_bytes());
    let payload_b64 = STANDARD.encode(builder.encode_payload());
    let mut retail_builder = builder.clone();
    let signed = builder.sign(signing_key.private_key());
    let signed_wire = signed.encode_wire_v1().expect("canonical signed V1 wire");
    let signed_fixture = format!(
        "{{\"schema\":\"iroha.browser_signed_transfer_fixture.v1\",\"test_only\":true,\"network_id\":{network_text},\"network_prefix\":753,\"authority\":{},\"authority_public_key_hex\":{},\"creation_time_ms\":1700000000000,\"ttl_ms\":5000,\"nonce\":42,\"payload_b64\":{},\"payload_hash_hex\":{},\"signature_b64\":{},\"signed_wire_b64\":{},\"transaction_hash_hex\":{}}}\n",
        norito::json::to_json(&authority_id).expect("authority"),
        norito::json::to_json(&authority_key).expect("public key"),
        norito::json::to_json(&payload_b64).expect("payload"),
        norito::json::to_json(&payload_hash).expect("payload hash"),
        norito::json::to_json(&STANDARD.encode(signed.signature().payload().payload()))
            .expect("signature"),
        norito::json::to_json(&STANDARD.encode(signed_wire)).expect("signed wire"),
        norito::json::to_json(&signed.hash_as_entrypoint().to_string()).expect("entrypoint hash")
    );
    let signed_filename = if sponsored {
        "browser_signed_transfer_sponsor_v1.json"
    } else {
        "browser_signed_transfer_v1.json"
    };
    std::fs::write(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc")
            .join(signed_filename),
        signed_fixture,
    )
    .expect("write native signed transfer golden");
    retail_builder.set_ttl(Duration::from_millis(100_000));
    let retail_payload = STANDARD.encode(retail_builder.encode_payload());
    let retail_payload_hash = hex::encode(retail_builder.payload_hash_bytes());
    let retail_signed = retail_builder.sign(signing_key.private_key());
    let retail_fixture = format!(
        "{{\"schema\":\"iroha.browser_signed_retail_transfer_fixture.v1\",\"test_only\":true,\"network_id\":{network_text},\"network_prefix\":753,\"authority\":{},\"authority_public_key_hex\":{},\"creation_time_ms\":1700000000000,\"ttl_ms\":100000,\"nonce\":42,\"payload_b64\":{},\"payload_hash_hex\":{},\"signature_b64\":{},\"signed_wire_b64\":{},\"transaction_hash_hex\":{}}}\n",
        norito::json::to_json(&authority_id).expect("authority"),
        norito::json::to_json(&authority_key).expect("key"),
        norito::json::to_json(&retail_payload).expect("payload"),
        norito::json::to_json(&retail_payload_hash).expect("hash"),
        norito::json::to_json(&STANDARD.encode(retail_signed.signature().payload().payload()))
            .expect("signature"),
        norito::json::to_json(
            &STANDARD.encode(retail_signed.encode_wire_v1().expect("retail wire"))
        )
        .expect("wire"),
        norito::json::to_json(&retail_signed.hash_as_entrypoint().to_string())
            .expect("entrypoint hash")
    );
    std::fs::write(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/browser_signed_retail_transfer_v1.json"),
        retail_fixture,
    )
    .expect("write native retail signed golden");
}
