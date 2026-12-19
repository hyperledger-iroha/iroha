//! Resumable transport for the signed DA ingest request.

use iroha_crypto::HashOf;
use iroha_data_model::{
    NetworkId,
    da::{
        ingest::DaIngestRequest,
        types::{BlobClass, BlobDigest, MetadataEncryption, MetadataVisibility},
    },
    taikai::TaikaiStreamBindingV1,
    transaction::SignedTransaction,
};
use iroha_model_base::topology::LaneId;
use norito::derive::{JsonDeserialize, JsonSerialize};

/// Fixed size of every transport part except the last.
pub const DA_UPLOAD_PART_BYTES: usize = 1024 * 1024;
/// Largest transmitted payload accepted by this transport.
pub const DA_UPLOAD_MAX_BYTES: usize = iroha_data_model::da::MAX_PAYLOAD_BYTES as usize;
/// Maximum HTTP JSON body for a part or final signed request metadata.
pub const DA_UPLOAD_REQUEST_MAX_BYTES: usize = 4 * DA_UPLOAD_PART_BYTES;

/// Identity of one producer's transmitted payload, before decompression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct DaUploadDescriptor {
    /// Genesis-derived network identity.
    pub network_id: NetworkId,
    /// Lane named by the opening transaction or ordinary DA admission policy.
    pub lane_id: LaneId,
    /// Replay epoch on that lane.
    pub epoch: u64,
    /// Paid opening transaction for a Taikai upload. Ordinary DA uses the lane's policy.
    #[norito(required)]
    pub stream_transaction: Option<HashOf<SignedTransaction>>,
    /// Total transmitted length in bytes.
    pub wire_bytes: u64,
    /// BLAKE3 digest of the exact transmitted bytes.
    pub wire_hash: BlobDigest,
}

impl DaUploadDescriptor {
    /// Read the immutable stream identifier carried by the signed ingest request.
    /// Torii authenticates the transaction against the committed execution result.
    ///
    /// # Errors
    /// Rejects missing, repeated, noncanonical or private Taikai references and an
    /// epoch inconsistent with the transaction.
    pub fn stream_for_request(
        request: &DaIngestRequest,
    ) -> Result<Option<HashOf<SignedTransaction>>, &'static str> {
        if request.blob_class != BlobClass::TaikaiSegment {
            return Ok(None);
        }
        let mut matches = request
            .metadata
            .items
            .iter()
            .filter(|item| item.key == "taikai.stream_transaction");
        let entry = matches.next().ok_or("missing Taikai stream transaction")?;
        if matches.next().is_some()
            || entry.visibility != MetadataVisibility::Public
            || entry.encryption != MetadataEncryption::None
        {
            return Err("expected one public Taikai stream transaction");
        }
        let text =
            std::str::from_utf8(&entry.value).map_err(|_| "invalid Taikai transaction encoding")?;
        let hash: HashOf<SignedTransaction> = text
            .parse()
            .map_err(|_| "invalid Taikai transaction hash")?;
        if hash.to_string() != text || TaikaiStreamBindingV1::new(hash).epoch() != request.epoch {
            return Err("Taikai transaction differs from the upload epoch or canonical hash");
        }
        Ok(Some(hash))
    }
}

/// An authenticated part-transfer request.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct DaUploadRequest {
    /// Descriptor common to every request for this payload.
    pub upload: DaUploadDescriptor,
    /// Operation applied to this producer's session.
    pub action: DaUploadAction,
}

/// Transfer operations on a single upload.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(tag = "kind", content = "value", deny_unknown_fields)]
pub enum DaUploadAction {
    /// Allocate or resume the matching upload, returning its first missing part.
    Begin,
    /// Write an immutable contiguous part.
    Put(DaUploadPart),
    /// Restore payload bytes and run ordinary signed ingest and pin authorization.
    Finish(Box<DaIngestRequest>),
    /// Release this exact upload.
    Release,
}

/// Encoded bytes of one authenticated part.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct DaUploadPart {
    /// Zero-based part index.
    pub index: u32,
    /// Standard padded base64 of the transmitted bytes.
    pub bytes_b64: String,
}

/// Durable upload progress returned by begin, put and release.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    JsonSerialize,
    JsonDeserialize,
    norito::derive::NoritoSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_torii_shared::da::upload::DaUploadProgress")]
pub struct DaUploadProgress {
    /// First contiguous part still required, or zero after release.
    pub next_part: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_descriptor_requires_an_explicit_stream_hash_or_null() {
        use iroha_crypto::Hash;
        let hash = HashOf::from_untyped_unchecked(Hash::new(b"paid stream"));
        for stream_transaction in [None, Some(hash)] {
            let upload = DaUploadDescriptor {
                network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                    Hash::new(b"genesis"),
                )),
                lane_id: LaneId::SINGLE,
                epoch: stream_transaction.map_or(1, |tx| TaikaiStreamBindingV1::new(tx).epoch()),
                stream_transaction,
                wire_bytes: 1,
                wire_hash: BlobDigest::new([0x55; 32]),
            };
            let encoded = norito::json::to_vec(&upload).unwrap();
            assert_eq!(
                norito::json::from_slice::<DaUploadDescriptor>(&encoded).unwrap(),
                upload
            );
            let mut fields = norito::json::to_value(&upload).unwrap();
            let value = fields
                .as_object_mut()
                .unwrap()
                .remove("stream_transaction")
                .unwrap();
            if stream_transaction.is_some() {
                assert!(value.as_str().unwrap().starts_with("hash:"));
            } else {
                assert!(value.is_null());
            }
            let missing = norito::json::to_vec(&fields).unwrap();
            assert!(norito::json::from_slice::<DaUploadDescriptor>(&missing).is_err());
        }
    }

    #[test]
    fn wire_digest_has_one_fixed_length_byte_array() {
        let hash = BlobDigest::new([0x9a; 32]);
        let value = norito::json::to_value(&hash).unwrap();
        let wrapped = value.as_array().unwrap();
        assert_eq!(wrapped.len(), 1);
        let bytes = wrapped[0].as_array().unwrap();
        assert_eq!(bytes.len(), 32);
        assert!(bytes.iter().all(|byte| byte.as_u64() == Some(0x9a)));
    }

    #[test]
    fn upload_control_messages_use_the_authored_tagged_json_shape() {
        for (action, expected) in [
            (DaUploadAction::Begin, r#"{"kind":"Begin","value":null}"#),
            (
                DaUploadAction::Release,
                r#"{"kind":"Release","value":null}"#,
            ),
        ] {
            let encoded = norito::json::to_vec(&action).unwrap();
            assert_eq!(encoded.as_slice(), expected.as_bytes());
            let restored: DaUploadAction = norito::json::from_slice(&encoded).unwrap();
            assert_eq!(norito::json::to_vec(&restored).unwrap(), encoded);
        }
        assert!(
            norito::json::from_str::<DaUploadProgress>(r#"{"next_part":1,"accepted":true}"#)
                .is_err()
        );
    }
}
