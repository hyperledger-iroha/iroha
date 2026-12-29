use super::*;
use iroha_data_model::confidential::ConfidentialStatus;
fn sample_hex32(fill: u8) -> String {
    hex::encode([fill; 32])
}
#[test]
fn mk_record_from_inputs_sets_optional_fields() {
    let vk_bytes = vec![1, 2, 3, 4];
    let inputs = VkRecordInputs {
        backend: "halo2/ipa".to_string(),
        version: 1,
        status: Some(ConfidentialStatus::Active),
        vk_bytes: Some(vk_bytes.clone()),
        commitment_hex: None,
        circuit_id: "circuit_alpha".to_string(),
        public_inputs_schema_hash_hex: sample_hex32(0xAA),
        curve: Some("pallas".to_string()),
        gas_schedule_id: Some("sched_default".to_string()),
        vk_len: Some(vk_bytes.len() as u32),
        max_proof_bytes: Some(8192),
        metadata_uri_cid: Some("ipfs://metadata".to_string()),
        vk_bytes_cid: Some("ipfs://vk_bytes".to_string()),
        activation_height: Some(100),
        withdraw_height: Some(300),
    };
    let record = mk_record_from_inputs(inputs).unwrap();
    assert_eq!(record.vk_len, vk_bytes.len() as u32);
    assert_eq!(record.max_proof_bytes, 8192);
    assert_eq!(record.metadata_uri_cid.as_deref(), Some("ipfs://metadata"));
    assert_eq!(record.vk_bytes_cid.as_deref(), Some("ipfs://vk_bytes"));
    assert_eq!(record.activation_height, Some(100));
    assert_eq!(record.withdraw_height, Some(300));
    assert!(record.key.is_some());
    assert_eq!(record.gas_schedule_id.as_deref(), Some("sched_default"));
}
#[test]
fn vk_record_detail_json_preserves_identity_and_exact_norito_archive() {
    let mut record = mk_record_from_inputs(VkRecordInputs {
        backend: "halo2/ipa".to_string(),
        version: 7,
        status: Some(ConfidentialStatus::Active),
        vk_bytes: Some(vec![1, 2, 3, 4]),
        commitment_hex: None,
        circuit_id: "confidential-unshield-v3".to_string(),
        public_inputs_schema_hash_hex: sample_hex32(0xA5),
        curve: Some("pallas".to_string()),
        gas_schedule_id: Some("halo2_default".to_string()),
        vk_len: Some(4),
        max_proof_bytes: Some(16_384),
        metadata_uri_cid: Some("ipfs://metadata".to_string()),
        vk_bytes_cid: Some("ipfs://vk".to_string()),
        activation_height: Some(10),
        withdraw_height: Some(20),
    })
    .unwrap();
    record.namespace = "offline_kagemusha".to_owned();
    record.owner_manifest_id = Some("builtin:confidential-unshield-v3".to_owned());
    let id = iroha_data_model::proof::VerifyingKeyId::new(
        "halo2/ipa",
        "recursive-kagemusha-unshield-v3",
    );
    let detail = vk_detail_to_json(&id, &record).unwrap();
    let detail_object = detail.as_object().unwrap();
    let object = detail_object
        .get("record")
        .and_then(norito::json::Value::as_object)
        .unwrap();
    assert_eq!(
        object
            .get("namespace")
            .and_then(norito::json::Value::as_str),
        Some(record.namespace.as_str())
    );
    assert_eq!(
        object
            .get("owner_manifest_id")
            .and_then(norito::json::Value::as_str),
        record.owner_manifest_id.as_deref()
    );
    let encoded = detail_object
        .get("record_norito_base64")
        .and_then(norito::json::Value::as_str)
        .unwrap();
    let archive = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    assert_eq!(archive, norito::to_bytes(&record).unwrap());
    let decoded: iroha_data_model::proof::VerifyingKeyRecord =
        norito::decode_from_bytes(&archive).unwrap();
    assert_eq!(&decoded.namespace, &record.namespace);
    assert_eq!(
        decoded.owner_manifest_id.as_ref(),
        record.owner_manifest_id.as_ref()
    );
    assert_eq!(decoded.key.as_ref(), record.key.as_ref());
    assert_eq!(decoded.activation_height, record.activation_height);
    assert_eq!(decoded.withdraw_height, record.withdraw_height);
    assert_eq!(decoded, record);
}
#[test]
fn mk_record_from_inputs_rejects_protocol_names_as_generic_backends() {
    for backend in [
        "halo2/ipa/orchard",
        "groth16/bls12-377",
        "penumbra-masp",
        "monero-fcmp++",
        "sis-hints-anoncred-pq-v0",
        "sis-with-hints",
        "post-quantum-masp",
        "unknown/privacy/backend",
    ] {
        let error = mk_record_from_inputs(VkRecordInputs {
            backend: backend.to_string(),
            version: 1,
            status: Some(ConfidentialStatus::Proposed),
            vk_bytes: None,
            commitment_hex: Some(sample_hex32(0x11)),
            circuit_id: "pending_circuit".to_string(),
            public_inputs_schema_hash_hex: sample_hex32(0xAA),
            curve: Some("pending".to_string()),
            gas_schedule_id: Some("sched_default".to_string()),
            vk_len: Some(32),
            max_proof_bytes: Some(8192),
            metadata_uri_cid: None,
            vk_bytes_cid: None,
            activation_height: None,
            withdraw_height: None,
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported generic OpenVerify backend"),
        );
    }
}
#[test]
fn mk_record_requires_vk_len_without_bytes() {
    let res = mk_record_from_inputs(VkRecordInputs {
        backend: "halo2/ipa".to_string(),
        version: 1,
        status: Some(ConfidentialStatus::Active),
        vk_bytes: None,
        commitment_hex: Some(sample_hex32(0x11)),
        circuit_id: "circuit_alpha".to_string(),
        public_inputs_schema_hash_hex: sample_hex32(0x22),
        curve: Some("pallas".to_string()),
        gas_schedule_id: Some("sched_default".to_string()),
        vk_len: None,
        max_proof_bytes: None,
        metadata_uri_cid: None,
        vk_bytes_cid: None,
        activation_height: None,
        withdraw_height: None,
    });
    assert!(res.is_err());
}
#[test]
fn mk_record_allows_missing_gas_schedule() {
    let record = mk_record_from_inputs(VkRecordInputs {
        backend: "halo2/ipa".to_string(),
        version: 1,
        status: Some(ConfidentialStatus::Active),
        vk_bytes: Some(vec![1, 2, 3]),
        commitment_hex: None,
        circuit_id: "circuit_alpha".to_string(),
        public_inputs_schema_hash_hex: sample_hex32(0x33),
        curve: Some("pallas".to_string()),
        gas_schedule_id: None,
        vk_len: Some(3),
        max_proof_bytes: None,
        metadata_uri_cid: None,
        vk_bytes_cid: None,
        activation_height: None,
        withdraw_height: None,
    })
    .unwrap();
    assert!(record.gas_schedule_id.is_none());
}
#[test]
fn mk_record_allows_withdrawn_status() {
    let record = mk_record_from_inputs(VkRecordInputs {
        backend: "halo2/ipa".to_string(),
        version: 1,
        status: Some(ConfidentialStatus::Withdrawn),
        vk_bytes: Some(vec![1, 2, 3]),
        commitment_hex: None,
        circuit_id: "circuit_alpha".to_string(),
        public_inputs_schema_hash_hex: sample_hex32(0x44),
        curve: Some("pallas".to_string()),
        gas_schedule_id: Some("sched_default".to_string()),
        vk_len: Some(3),
        max_proof_bytes: None,
        metadata_uri_cid: None,
        vk_bytes_cid: None,
        activation_height: None,
        withdraw_height: None,
    })
    .unwrap();
    assert_eq!(record.status, ConfidentialStatus::Withdrawn);
}
#[test]
fn mk_record_rejects_inconsistent_heights() {
    let res = mk_record_from_inputs(VkRecordInputs {
        backend: "halo2/ipa".to_string(),
        version: 1,
        status: Some(ConfidentialStatus::Active),
        vk_bytes: Some(vec![1, 2, 3]),
        commitment_hex: None,
        circuit_id: "circuit_alpha".to_string(),
        public_inputs_schema_hash_hex: sample_hex32(0x55),
        curve: Some("pallas".to_string()),
        gas_schedule_id: Some("sched_default".to_string()),
        vk_len: Some(3),
        max_proof_bytes: None,
        metadata_uri_cid: None,
        vk_bytes_cid: None,
        activation_height: Some(200),
        withdraw_height: Some(100),
    });
    assert!(res.is_err());
}
