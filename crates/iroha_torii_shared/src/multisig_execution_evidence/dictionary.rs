//! Optional transport for a complete canonical evidence frame. A dictionary is
//! locally provisioned compression data. The reconstructed frame still crosses the ordinary
//! canonical decoder and the consumer's certified World and selector checks.
use iroha_data_model::sumeragi_finality::WorldStateRootReferenceV1;
use sha2::{Digest as _, Sha256};
use std::io;
use zstd::zstd_safe::{CParameter, DParameter};

/// SHA-256 of the exact local reference advertised on a Norito evidence GET.
pub const REQUEST_HEADER: &str = "x-iroha-evidence-dictionary";
/// Encoding of a single Zstandard frame against the negotiated reference.
pub const MEDIA_TYPE: &str = "application/vnd.iroha.multisig-evidence.v1+zstd-dictionary";
/// Maximum reference and expanded evidence frame supported by this optional transport.
pub const MAX_ORIGINAL: usize = 32 * 1024 * 1024;
/// A low-similarity response uses normal full Norito.
pub const MAX_ENCODED: usize = 2 * 1024 * 1024;

/// One explicitly installed reference, identical on the publisher and reader.
pub struct Dictionary {
    digest: String,
    bytes: Vec<u8>,
    roots: Option<WorldStateRootReferenceV1>,
}

impl Dictionary {
    /// Prepare an explicit, digest-pinned reference before serving requests.
    /// A Torii host can attach the result as an `Arc<Dictionary>` request extension.
    /// A reference that is not a canonical evidence frame only supports compression.
    ///
    /// # Errors
    /// Refuses an empty or oversized reference and any mismatch with the supplied
    /// lowercase SHA-256 digest.
    pub fn new(bytes: Vec<u8>, expected_digest: &str) -> io::Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_ORIGINAL {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let digest = hex::encode(Sha256::digest(&bytes));
        if digest != expected_digest {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let roots = super::decode_unverified_multisig_execution_evidence_v1(&bytes)
            .ok()
            .and_then(|evidence| WorldStateRootReferenceV1::new(evidence.world_snapshot).ok());
        Ok(Self {
            digest,
            bytes,
            roots,
        })
    }

    /// Identify the exact bytes already held by this reader.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Reusable accumulator contributions for a canonical evidence dictionary.
    pub fn world_root_reference(&self) -> Option<&WorldStateRootReferenceV1> {
        self.roots.as_ref()
    }

    /// Encode within the caller's output allowance. A refusal selects full Norito.
    ///
    /// # Errors
    /// Refuses unsupported sizes and reports compressor initialization or encoding failures.
    pub fn compress_into(&self, original: &[u8], out: &mut [u8]) -> io::Result<usize> {
        if original.is_empty() || original.len() > MAX_ORIGINAL || out.len() > MAX_ENCODED {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut encoder = zstd::zstd_safe::CCtx::try_create().ok_or(io::ErrorKind::OutOfMemory)?;
        let failure = |_| io::Error::from(io::ErrorKind::InvalidData);
        encoder
            .set_parameter(CParameter::CompressionLevel(3))
            .map_err(failure)?;
        encoder
            .set_parameter(CParameter::WindowLog(26))
            .map_err(failure)?;
        encoder
            .set_parameter(CParameter::EnableLongDistanceMatching(true))
            .map_err(failure)?;
        encoder
            .set_parameter(CParameter::ContentSizeFlag(true))
            .map_err(failure)?;
        encoder
            .set_parameter(CParameter::ChecksumFlag(true))
            .map_err(failure)?;
        encoder.ref_prefix(&self.bytes).map_err(failure)?;
        encoder.compress2(out, original).map_err(failure)
    }

    /// Restore exactly one bounded frame. Refuse trailing frames, unknown output
    /// sizes and oversized windows before returning allocation to the native parser.
    ///
    /// # Errors
    /// Refuses malformed or oversized frames, allocation failure and decompression errors.
    pub fn restore(&self, encoded: &[u8]) -> io::Result<Vec<u8>> {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        if encoded.is_empty()
            || encoded.len() > MAX_ENCODED
            || zstd::zstd_safe::find_frame_compressed_size(encoded).ok() != Some(encoded.len())
        {
            return Err(bad());
        }
        let size = zstd::zstd_safe::get_frame_content_size(encoded)
            .map_err(|_| bad())?
            .ok_or_else(bad)?;
        if size == 0 || size > MAX_ORIGINAL as u64 {
            return Err(bad());
        }
        let mut decoder = zstd::zstd_safe::DCtx::try_create().ok_or(io::ErrorKind::OutOfMemory)?;
        decoder
            .set_parameter(DParameter::WindowLogMax(26))
            .map_err(|_| bad())?;
        decoder.ref_prefix(&self.bytes).map_err(|_| bad())?;
        let mut original = Vec::new();
        original
            .try_reserve_exact(size as usize)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let n = decoder
            .decompress(&mut original, encoded)
            .map_err(|_| bad())?;
        if n != size as usize || original.len() != n {
            return Err(bad());
        }
        Ok(original)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_bounded_single_frame() {
        let bytes: Vec<u8> = (0..131072u32).flat_map(u32::to_le_bytes).collect();
        let digest = hex::encode(Sha256::digest(&bytes));
        assert!(Dictionary::new(Vec::new(), &digest).is_err());
        assert!(Dictionary::new(bytes.clone(), &"00".repeat(32)).is_err());
        let dictionary = Dictionary::new(bytes.clone(), &digest).unwrap();
        assert_eq!(dictionary.digest(), digest);
        assert!(dictionary.world_root_reference().is_none());
        let mut original = bytes;
        original.splice(567..640, b"changed canonical bytes".iter().copied());
        let mut encoded = vec![0; 16 * 1024];
        let size = dictionary.compress_into(&original, &mut encoded).unwrap();
        encoded.truncate(size);
        assert!(size < original.len() / 10);
        assert_eq!(dictionary.restore(&encoded).unwrap(), original);
        assert!(dictionary.restore(&encoded[..size - 1]).is_err());
        encoded.push(0);
        assert!(dictionary.restore(&encoded).is_err());
    }
}
