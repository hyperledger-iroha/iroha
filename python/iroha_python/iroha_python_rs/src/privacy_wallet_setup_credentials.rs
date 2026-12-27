//! Unsigned public origin instructions for Vega, ZK-AMS and ZK-X509.
#[path = "privacy_wallet_setup_x509.rs"]
mod x509;

use super::{INVALID, Result};
use iroha_core_privacy::privacy_engines::p256::CompressedPointV1;
use iroha_data_model::{
    isi::{
        InstructionBox,
        privacy::{BootstrapPrivacyZkAmsRegistryV1, RegisterPrivacyVegaIssuerV1},
    },
    privacy::{
        PrivacyCredentialDocumentTypeV1, PrivacyIssuerIdV1, PrivacyP256PointV1,
        PrivacyPolicyDigestV1, PrivacyPolicyIdV1, PrivacyRootV1, PrivacyRuntimeProtocolIdV1,
        PrivacyVegaIssuerRecordLifecycleV1, PrivacyVegaIssuerRecordV1,
        PrivacyVegaMdlDigestAlgorithmV1, PrivacyVegaMdlNamespaceV1,
        PrivacyVegaMdlSignatureAlgorithmV1, PrivacyZkAmsRegistryBootstrapV1,
        PrivacyZkAmsRegistryIdV1, VEGA_INITIAL_ISSUER_RECORD_EPOCH_V1,
        ZK_AMS_REGISTRY_BOOTSTRAP_INITIAL_EPOCH_V1,
    },
};
use norito::json::{Map, Value};

fn nonzero_hex<const N: usize>(params: &Map, name: &str) -> Result<[u8; N]> {
    let text = params.get(name).and_then(Value::as_str).ok_or(INVALID)?;
    let mut bytes = [0; N];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| INVALID)?;
    if bytes == [0; N] || hex::encode(bytes) != text {
        return Err(INVALID);
    }
    Ok(bytes)
}

fn issuer(params: &Map) -> Result<(PrivacyIssuerIdV1, PrivacyP256PointV1)> {
    let issuer_id = PrivacyIssuerIdV1::new(nonzero_hex(params, "issuer_id_hex")?);
    let key = nonzero_hex::<33>(params, "issuer_public_key_hex")?;
    // The data-model wrapper alone does not check curve membership.
    CompressedPointV1::from_slice(&key).map_err(|_| INVALID)?;
    Ok((issuer_id, PrivacyP256PointV1::new(key)))
}

pub(super) fn build(protocol: &str, step: &str, params: &Map) -> Result<InstructionBox> {
    use PrivacyRuntimeProtocolIdV1::{
        IrohaZkAmsV1, IrohaZkX509StarkP256V1, VegaExistingCredentialZkV1,
    };

    let protocol = PrivacyRuntimeProtocolIdV1::from_canonical_label(protocol).ok_or(INVALID)?;
    // Each arm reads every required field. Exact counts exclude additional input.
    match (protocol, step, params.len()) {
        (IrohaZkX509StarkP256V1, _, _) => x509::build(step, params),
        (VegaExistingCredentialZkV1, "register_issuer", 2) => {
            let (issuer_id, issuer_public_key) = issuer(params)?;
            let record = PrivacyVegaIssuerRecordV1::new(
                issuer_id,
                VEGA_INITIAL_ISSUER_RECORD_EPOCH_V1,
                issuer_public_key,
                PrivacyCredentialDocumentTypeV1::Iso18013_5Mdl,
                PrivacyVegaMdlNamespaceV1::OrgIso18013_5_1,
                PrivacyVegaMdlDigestAlgorithmV1::Sha256,
                PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
                PrivacyVegaMdlSignatureAlgorithmV1::CoseSign1Es256,
                None,
                PrivacyVegaIssuerRecordLifecycleV1::Active,
            )
            .map_err(|_| INVALID)?;
            record.validate_initial().map_err(|_| INVALID)?;
            Ok(RegisterPrivacyVegaIssuerV1::new(record).into())
        }
        (IrohaZkAmsV1, "bootstrap_registry", 6) => {
            let (issuer_id, issuer_public_key) = issuer(params)?;
            let bootstrap = PrivacyZkAmsRegistryBootstrapV1 {
                issuer_id,
                issuer_public_key,
                registry_id: PrivacyZkAmsRegistryIdV1::new(nonzero_hex(params, "registry_id_hex")?),
                policy_id: PrivacyPolicyIdV1::new(nonzero_hex(params, "policy_id_hex")?),
                policy_digest: PrivacyPolicyDigestV1::new(nonzero_hex(
                    params,
                    "policy_digest_hex",
                )?),
                initial_registry_root: PrivacyRootV1::new(nonzero_hex(
                    params,
                    "initial_registry_root_hex",
                )?),
                initial_registry_epoch: ZK_AMS_REGISTRY_BOOTSTRAP_INITIAL_EPOCH_V1,
            };
            bootstrap.validate().map_err(|_| INVALID)?;
            Ok(BootstrapPrivacyZkAmsRegistryV1::new(bootstrap).into())
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VEGA: &str = "vega-existing-credential-zk-v1";
    const AMS: &str = "iroha-zk-ams-v1";
    // Public P-256 generator in compressed SEC1 form.
    const KEY: &str = "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";

    fn issuer_params() -> Map {
        Map::from([
            ("issuer_id_hex".into(), Value::String("ab".repeat(32))),
            ("issuer_public_key_hex".into(), Value::String(KEY.into())),
        ])
    }

    fn registry_params() -> Map {
        let mut params = issuer_params();
        for (field, byte) in [
            ("registry_id_hex", "cd"),
            ("policy_id_hex", "ef"),
            ("policy_digest_hex", "1a"),
            ("initial_registry_root_hex", "2b"),
        ] {
            params.insert(field.into(), Value::String(byte.repeat(32)));
        }
        params
    }

    fn round_trip(protocol: &str, step: &str, params: &Map) -> InstructionBox {
        let instruction = build(protocol, step, params).unwrap();
        let wire = norito::to_bytes(&instruction).unwrap();
        let decoded = norito::decode_from_bytes::<InstructionBox>(&wire).unwrap();
        assert_eq!(norito::to_bytes(&decoded).unwrap(), wire);
        decoded
    }

    #[test]
    fn vega_registers_an_active_self_digested_origin() {
        let instruction = round_trip(VEGA, "register_issuer", &issuer_params());
        let record = instruction
            .as_any()
            .downcast_ref::<RegisterPrivacyVegaIssuerV1>()
            .unwrap()
            .record;
        record.validate_initial().unwrap();
        assert_eq!(record.issuer_id, PrivacyIssuerIdV1::new([0xab; 32]));
        assert_eq!(hex::encode(record.issuer_public_key.as_bytes()), KEY);
        assert_eq!(record.record_epoch, 1);
        assert_eq!(record.previous_record_digest, None);
        assert_eq!(record.lifecycle, PrivacyVegaIssuerRecordLifecycleV1::Active);
        assert_eq!(record.record_digest, record.compute_record_digest());
    }

    #[test]
    fn ams_bootstraps_the_exact_registry_policy_and_root() {
        let instruction = round_trip(AMS, "bootstrap_registry", &registry_params());
        let bootstrap = instruction
            .as_any()
            .downcast_ref::<BootstrapPrivacyZkAmsRegistryV1>()
            .unwrap()
            .bootstrap;
        bootstrap.validate().unwrap();
        assert_eq!(bootstrap.issuer_id, PrivacyIssuerIdV1::new([0xab; 32]));
        assert_eq!(hex::encode(bootstrap.issuer_public_key.as_bytes()), KEY);
        assert_eq!(
            bootstrap.registry_id,
            PrivacyZkAmsRegistryIdV1::new([0xcd; 32])
        );
        assert_eq!(bootstrap.policy_id, PrivacyPolicyIdV1::new([0xef; 32]));
        assert_eq!(
            bootstrap.policy_digest,
            PrivacyPolicyDigestV1::new([0x1a; 32])
        );
        assert_eq!(
            bootstrap.initial_registry_root,
            PrivacyRootV1::new([0x2b; 32])
        );
        assert_eq!(bootstrap.initial_registry_epoch, 1);
    }

    #[test]
    fn rejects_mismatched_selectors_and_noncanonical_or_extra_fields() {
        for (protocol, step, params) in [
            (VEGA, "register_issuer", issuer_params()),
            (AMS, "bootstrap_registry", registry_params()),
        ] {
            let (other_protocol, other_step) = if protocol == VEGA {
                (AMS, "bootstrap_registry")
            } else {
                (VEGA, "register_issuer")
            };
            assert!(matches!(build(other_protocol, step, &params), Err(INVALID)));
            assert!(matches!(build(protocol, other_step, &params), Err(INVALID)));
            assert!(matches!(
                build(&protocol.to_uppercase(), step, &params),
                Err(INVALID)
            ));
            let mut extra = params.clone();
            extra.insert("epoch".into(), Value::String("1".into()));
            assert!(matches!(build(protocol, step, &extra), Err(INVALID)));
            for (name, value) in &params {
                let text = value.as_str().unwrap();
                let mut bad = params.clone();
                bad.remove(name);
                assert!(matches!(build(protocol, step, &bad), Err(INVALID)));
                bad.insert("unknown_hex".into(), value.clone());
                assert!(matches!(build(protocol, step, &bad), Err(INVALID)));
                for replacement in [
                    Value::Null,
                    Value::String("0".repeat(text.len())),
                    Value::String(text.to_ascii_uppercase()),
                    Value::String(text[2..].to_owned()),
                    Value::String(format!("{text}00")),
                    Value::String("x".repeat(text.len())),
                ] {
                    let mut bad = params.clone();
                    bad.insert(name.clone(), replacement);
                    assert!(
                        matches!(build(protocol, step, &bad), Err(INVALID)),
                        "{name}"
                    );
                }
            }
        }
    }

    #[test]
    fn rejects_bad_sec1_prefix_and_invalid_p256_coordinates_for_both_origins() {
        for (protocol, step, mut params) in [
            (VEGA, "register_issuer", issuer_params()),
            (AMS, "bootstrap_registry", registry_params()),
        ] {
            for key in [format!("04{}", &KEY[2..]), format!("02{}", "ff".repeat(32))] {
                params.insert("issuer_public_key_hex".into(), Value::String(key));
                assert!(matches!(build(protocol, step, &params), Err(INVALID)));
            }
        }
    }
}
