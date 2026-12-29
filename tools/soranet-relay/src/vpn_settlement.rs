//! Settlement artifact of a paid VPN session.
//!
//! The relay writes one artifact when a session ends. The settlement tool verifies it and prints
//! the ledger instruction that the operator signs. Both use this definition.

use std::{error::Error, fmt, path::Path};

use iroha_data_model::{
    isi::{InstructionBox, vpn::SettleVpnLease},
    soranet::vpn::{VpnSignedSessionReceiptV1, VpnUsageVoucherV1},
};
use iroha_primitives::numeric::Quantity;
use norito::{
    DecodeLimits,
    codec::{Decode, Encode as _},
    derive::{JsonDeserialize, JsonSerialize},
    json,
};

use crate::config::read_bounded_private_regular_file;

/// Maximum on-disk size of one record in the settlement spool.
pub const VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1: usize = 64 * 1024;
/// Maximum number of directory entries in one settlement spool.
pub const VPN_SETTLEMENT_SPOOL_MAX_ENTRIES_V1: usize = 8_192;
/// Prefix of the file name of a settlement artifact.
pub const VPN_SETTLEMENT_ARTIFACT_PREFIX_V1: &str = "vpn-settlement-";
/// Suffix of the file name of a settlement artifact.
pub const VPN_SETTLEMENT_ARTIFACT_SUFFIX_V1: &str = ".json";
/// Torii route that validates the evidence and returns the settlement instruction.
pub const VPN_RECEIPT_PATH_V1: &str = "/v1/vpn/receipts";

const JSON_MAX_FIELD_BYTES: usize = 32 * 1024;
const JSON_MAX_TOTAL_STRING_BYTES: usize = 60 * 1024;
const JSON_MAX_SEQUENCE_ELEMENTS: usize = 32;
const JSON_MAX_TOTAL_ELEMENTS: usize = 64;
const JSON_MAX_ALLOCATED_BYTES: usize = 256 * 1024;
const JSON_MAX_DEPTH: usize = 6;

/// Reason for refusing a settlement artifact. It never quotes the artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VpnSettlementArtifactError {
    /// The bytes are not the canonical bounded encoding.
    #[error("the VPN settlement file is not a valid bounded record")]
    Encoding,
    /// The version or the submission route is not the supported one.
    #[error("the VPN settlement artifact has an unsupported version or receipt path")]
    Unsupported,
    /// The receipt, the voucher or a signature is invalid.
    #[error("the VPN settlement artifact does not contain valid signed evidence")]
    Evidence,
    /// The readable fields differ from the signed evidence.
    #[error("the VPN settlement artifact metadata differs from its signed evidence")]
    Metadata,
}

/// Body of the receipt submission.
#[derive(Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
pub struct VpnSettlementSubmitRequest {
    /// Norito encoding of the relay-signed receipt.
    pub relay_receipt_hex: String,
    /// Norito encoding of the newest client-signed voucher.
    pub client_voucher_hex: String,
    /// Ledger lease that pays for the session.
    pub lease_id_hex: String,
}

/// Evidence with which the operator settles one paid session.
#[derive(Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
pub struct VpnSettlementArtifact {
    /// Always 1.
    pub version: u8,
    /// Relay clock at which the session was closed.
    pub generated_at_ms: u64,
    /// Session named by the evidence.
    pub session_id_hex: String,
    /// Quote named by the evidence.
    pub quote_id_hex: String,
    /// Payment transaction named by the evidence.
    pub payment_tx_hash_hex: String,
    /// Fee that the recorded usage earned.
    pub earned_fee: Quantity,
    /// Always [`VPN_RECEIPT_PATH_V1`].
    pub torii_receipt_path: String,
    /// Evidence in the form in which Torii accepts it.
    pub submit_receipt_request: VpnSettlementSubmitRequest,
}

impl fmt::Debug for VpnSettlementArtifact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VpnSettlementArtifact(<redacted>)")
    }
}

/// Signed evidence of a settlement artifact.
pub struct VpnSettlementEvidence {
    /// Relay-signed receipt.
    pub receipt: VpnSignedSessionReceiptV1,
    /// Newest client-signed voucher.
    pub voucher: VpnUsageVoucherV1,
    /// Ledger lease that pays for the session.
    pub lease_id: [u8; 32],
}

impl VpnSettlementEvidence {
    /// Ledger instruction that pays the earned fee to the operator and the rest to the client.
    #[must_use]
    pub fn into_instruction(self) -> InstructionBox {
        SettleVpnLease::new(self.lease_id, self.receipt, self.voucher).into()
    }
}

impl VpnSettlementArtifact {
    /// Build the artifact of one closed session.
    #[must_use]
    pub fn new(evidence: &VpnSettlementEvidence, generated_at_ms: u64) -> Self {
        let receipt = &evidence.receipt.receipt;
        Self {
            version: 1,
            generated_at_ms,
            session_id_hex: hex::encode(receipt.session_id),
            quote_id_hex: hex::encode(receipt.quote_id),
            payment_tx_hash_hex: hex::encode(receipt.payment_tx_hash),
            earned_fee: receipt.earned_fee.clone(),
            torii_receipt_path: VPN_RECEIPT_PATH_V1.to_owned(),
            submit_receipt_request: VpnSettlementSubmitRequest {
                relay_receipt_hex: hex::encode(evidence.receipt.encode()),
                client_voucher_hex: hex::encode(evidence.voucher.encode()),
                lease_id_hex: hex::encode(evidence.lease_id),
            },
        }
    }

    /// File name of the artifact. One lease has one settlement, so the lease names the file.
    #[must_use]
    pub fn file_name(&self) -> String {
        format!(
            "{VPN_SETTLEMENT_ARTIFACT_PREFIX_V1}{}{VPN_SETTLEMENT_ARTIFACT_SUFFIX_V1}",
            self.submit_receipt_request.lease_id_hex
        )
    }

    /// Encode the artifact for the spool.
    ///
    /// # Errors
    /// Returns an error when the encoding exceeds the size limit.
    pub fn to_json(&self) -> Result<Vec<u8>, VpnSettlementArtifactError> {
        encode_record(self)
    }

    /// Decode an artifact and verify that its metadata and signatures agree.
    ///
    /// # Errors
    /// Returns an error when the bytes, the evidence or the metadata are invalid.
    pub fn from_json(
        bytes: &[u8],
    ) -> Result<(Self, VpnSettlementEvidence), VpnSettlementArtifactError> {
        let artifact: Self = decode_record(bytes)?;
        if artifact.version != 1 || artifact.torii_receipt_path != VPN_RECEIPT_PATH_V1 {
            return Err(VpnSettlementArtifactError::Unsupported);
        }
        let request = &artifact.submit_receipt_request;
        let evidence = VpnSettlementEvidence {
            receipt: decode_hex(&request.relay_receipt_hex)
                .ok_or(VpnSettlementArtifactError::Evidence)?,
            voucher: decode_hex(&request.client_voucher_hex)
                .ok_or(VpnSettlementArtifactError::Evidence)?,
            lease_id: decode_array(&request.lease_id_hex)
                .ok_or(VpnSettlementArtifactError::Evidence)?,
        };
        let receipt = &evidence.receipt.receipt;
        if evidence.receipt.verify().is_err()
            || evidence.voucher.verify().is_err()
            || receipt.client_voucher_hash != evidence.voucher.hash()
            || receipt.highest_voucher_sequence != evidence.voucher.body.sequence
        {
            return Err(VpnSettlementArtifactError::Evidence);
        }
        if Self::new(&evidence, artifact.generated_at_ms) != artifact {
            return Err(VpnSettlementArtifactError::Metadata);
        }
        Ok((artifact, evidence))
    }
}

/// Read one settlement file and render its instruction for `iroha tx prepare`.
///
/// # Errors
/// Returns an error when the file is not private, exceeds its size limit or holds invalid evidence.
pub fn read_settlement_instruction(path: &Path) -> Result<String, Box<dyn Error + Send + Sync>> {
    let bytes = read_bounded_private_regular_file(
        path,
        VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1,
        "VPN settlement file",
    )?;
    let (_, evidence) = VpnSettlementArtifact::from_json(&bytes)?;
    // The ledger client reads a list of instructions.
    Ok(json::to_json(&vec![evidence.into_instruction()])?)
}

/// Encode a spool record as bounded JSON with a final newline.
pub(crate) fn encode_record<T: json::JsonSerialize>(
    record: &T,
) -> Result<Vec<u8>, VpnSettlementArtifactError> {
    let mut bytes =
        json::to_vec_pretty(record).map_err(|_| VpnSettlementArtifactError::Encoding)?;
    bytes.push(b'\n');
    if bytes.len() > VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1 {
        return Err(VpnSettlementArtifactError::Encoding);
    }
    Ok(bytes)
}

/// Decode a spool record under fixed limits.
pub(crate) fn decode_record<T: json::JsonDeserialize>(
    bytes: &[u8],
) -> Result<T, VpnSettlementArtifactError> {
    let preflight = json::JsonPreflightLimits::new(
        VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1,
        JSON_MAX_TOTAL_ELEMENTS + 1,
        VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1,
        JSON_MAX_FIELD_BYTES,
        JSON_MAX_TOTAL_STRING_BYTES,
        JSON_MAX_SEQUENCE_ELEMENTS,
        0,
        JSON_MAX_TOTAL_ELEMENTS,
        JSON_MAX_TOTAL_ELEMENTS,
        JSON_MAX_DEPTH,
    );
    json::preflight_slice(bytes, preflight).map_err(|_| VpnSettlementArtifactError::Encoding)?;
    let limits = DecodeLimits::new(
        JSON_MAX_SEQUENCE_ELEMENTS,
        JSON_MAX_FIELD_BYTES,
        JSON_MAX_TOTAL_ELEMENTS,
        JSON_MAX_ALLOCATED_BYTES,
        JSON_MAX_DEPTH,
    );
    norito::with_decode_limits_scope(limits, || json::from_slice(bytes))
        .map_err(|_| VpnSettlementArtifactError::Encoding)
}

/// Decode a canonical lowercase hexadecimal Norito value.
pub(crate) fn decode_hex<T: Decode>(text: &str) -> Option<T> {
    let bytes = hex::decode(text).ok()?;
    if hex::encode(&bytes) != text {
        return None;
    }
    let mut remaining = bytes.as_slice();
    let value = T::decode(&mut remaining).ok()?;
    remaining.is_empty().then_some(value)
}

/// Decode a canonical lowercase hexadecimal byte array.
pub(crate) fn decode_array<const LENGTH: usize>(text: &str) -> Option<[u8; LENGTH]> {
    let mut bytes = [0_u8; LENGTH];
    hex::decode_to_slice(text, &mut bytes).ok()?;
    (hex::encode(bytes) == text).then_some(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::soranet::vpn::{
        VpnExitClassV1, VpnSessionReceiptV1, VpnUsageVoucherBodyV1,
    };

    use super::*;

    /// Signed evidence of a small session.
    pub(crate) fn evidence() -> VpnSettlementEvidence {
        let key = |seed: u8| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
        };
        let relay = key(3);
        let relay_id: [u8; 32] = relay
            .public_key()
            .try_to_bytes()
            .expect("fixture relay key")
            .1
            .try_into()
            .expect("Ed25519 key length");
        let voucher = VpnUsageVoucherV1::try_sign(
            VpnUsageVoucherBodyV1 {
                session_id: [1; 16],
                quote_id: [2; 32],
                relay_id,
                sequence: 7,
                ingress_bytes: 100,
                egress_bytes: 200,
                active_ms: 5_000,
                issued_at_ms: 1_000,
            },
            key(4).private_key(),
        )
        .expect("fixture voucher");
        let receipt = VpnSessionReceiptV1 {
            session_id: [1; 16],
            quote_id: [2; 32],
            payment_tx_hash: [5; 32],
            account_hash: [6; 32],
            relay_id,
            ingress_bytes: 10,
            egress_bytes: 20,
            cover_bytes: 0,
            uptime_secs: 2,
            started_at_ms: 1_000,
            ended_at_ms: 3_000,
            exit_class: VpnExitClassV1::Standard,
            meter_hash: [8; 32],
            earned_fee: Quantity::zero(),
            highest_voucher_sequence: 7,
            client_voucher_hash: voucher.hash(),
        };
        VpnSettlementEvidence {
            receipt: VpnSignedSessionReceiptV1::try_sign(receipt, relay.private_key())
                .expect("fixture receipt"),
            voucher,
            lease_id: [9; 32],
        }
    }

    #[test]
    fn artifacts_roundtrip_with_their_evidence() {
        let artifact = VpnSettlementArtifact::new(&evidence(), 4_000);
        assert_eq!(
            artifact.file_name(),
            format!("vpn-settlement-{}.json", "09".repeat(32))
        );
        let bytes = artifact.to_json().expect("bounded artifact");
        let (decoded, decoded_evidence) =
            VpnSettlementArtifact::from_json(&bytes).expect("valid artifact");
        assert_eq!(decoded, artifact);
        assert_eq!(decoded_evidence.lease_id, [9; 32]);
        assert_eq!(decoded_evidence.voucher, evidence().voucher);
        assert_eq!(format!("{artifact:?}"), "VpnSettlementArtifact(<redacted>)");
    }

    /// Write a settlement file as the relay does.
    fn write_private(path: &Path, bytes: &[u8]) {
        #[cfg(windows)]
        iroha_fs::PrivateDirectory::open(path.parent().expect("fixture parent"))
            .expect("protected settlement directory")
            .write_atomic(
                path.file_name().expect("settlement file name"),
                bytes,
                iroha_fs::PublishMode::Replace,
            )
            .expect("publish private settlement file");
        #[cfg(not(windows))]
        std::fs::write(path, bytes).expect("write settlement file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .expect("restrict settlement file");
        }
    }

    #[test]
    fn a_settlement_file_becomes_the_instruction_of_its_lease() {
        let directory = crate::tests::private_test_tempdir_in(std::env::temp_dir());
        let root = directory
            .path()
            .canonicalize()
            .expect("canonical directory");
        let artifact = VpnSettlementArtifact::new(&evidence(), 4_000);
        let path = root.join(artifact.file_name());
        write_private(&path, &artifact.to_json().expect("bounded artifact"));

        let rendered = read_settlement_instruction(&path).expect("valid settlement file");
        let instructions: Vec<InstructionBox> =
            json::from_json(&rendered).expect("the ledger client reads the output");
        let [instruction] = instructions.as_slice() else {
            panic!("one session has one instruction");
        };
        let settle = instruction
            .as_any()
            .downcast_ref::<SettleVpnLease>()
            .expect("settlement instruction");
        assert_eq!(settle.lease_id, [9; 32]);
        assert_eq!(settle.relay_receipt, evidence().receipt);
        assert_eq!(settle.client_voucher, evidence().voucher);
    }

    #[test]
    fn unsafe_or_altered_settlement_files_give_no_instruction() {
        let directory = crate::tests::private_test_tempdir_in(std::env::temp_dir());
        let root = directory
            .path()
            .canonicalize()
            .expect("canonical directory");
        let path = root.join("settlement.json");
        let mut artifact = VpnSettlementArtifact::new(&evidence(), 4_000);
        write_private(&path, &artifact.to_json().expect("bounded artifact"));
        #[cfg(windows)]
        {
            let inherited = root.join("inherited.json");
            std::fs::write(&inherited, artifact.to_json().expect("bounded artifact"))
                .expect("ordinary file with inherited access");
            assert!(read_settlement_instruction(&inherited).is_err());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
                .expect("make the file readable for others");
            assert!(read_settlement_instruction(&path).is_err());
        }
        artifact.earned_fee = Quantity::from(1_u32);
        write_private(&path, &artifact.to_json().expect("bounded artifact"));
        let error = read_settlement_instruction(&path).expect_err("altered fee");
        assert_eq!(
            error.downcast_ref::<VpnSettlementArtifactError>(),
            Some(&VpnSettlementArtifactError::Metadata)
        );
    }

    #[test]
    fn artifacts_with_altered_fields_are_refused() {
        type Change = fn(&mut VpnSettlementArtifact);
        let cases: [(Change, VpnSettlementArtifactError); 7] = [
            (|a| a.version = 2, VpnSettlementArtifactError::Unsupported),
            (
                |a| a.torii_receipt_path = "/v1/other".to_owned(),
                VpnSettlementArtifactError::Unsupported,
            ),
            (
                |a| a.session_id_hex = "00".repeat(16),
                VpnSettlementArtifactError::Metadata,
            ),
            (
                |a| a.earned_fee = Quantity::from(1_u32),
                VpnSettlementArtifactError::Metadata,
            ),
            (
                |a| a.submit_receipt_request.lease_id_hex.push('0'),
                VpnSettlementArtifactError::Evidence,
            ),
            (
                |a| a.submit_receipt_request.relay_receipt_hex.push_str("00"),
                VpnSettlementArtifactError::Evidence,
            ),
            (
                |a| a.submit_receipt_request.client_voucher_hex = "00".to_owned(),
                VpnSettlementArtifactError::Evidence,
            ),
        ];
        for (index, (change, expected)) in cases.into_iter().enumerate() {
            let mut artifact = VpnSettlementArtifact::new(&evidence(), 4_000);
            change(&mut artifact);
            let bytes = artifact.to_json().expect("bounded artifact");
            assert_eq!(
                VpnSettlementArtifact::from_json(&bytes).err(),
                Some(expected),
                "case {index}"
            );
        }
    }

    #[test]
    fn records_are_bounded_and_canonical() {
        assert_eq!(
            VpnSettlementArtifact::from_json(b"{}").err(),
            Some(VpnSettlementArtifactError::Encoding)
        );
        let mut artifact = VpnSettlementArtifact::new(&evidence(), 4_000);
        artifact.torii_receipt_path = "x".repeat(VPN_SETTLEMENT_SPOOL_MAX_BYTES_V1);
        assert!(artifact.to_json().is_err());
        assert_eq!(decode_array::<2>("0aff"), Some([0x0a, 0xff]));
        assert_eq!(decode_array::<2>("0AFF"), None);
        assert_eq!(decode_array::<2>("0a"), None);
        assert_eq!(decode_hex::<u8>("zz"), None);
    }
}
