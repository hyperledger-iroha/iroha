//! Optional transport for a complete canonical evidence frame. A dictionary is
//! locally provisioned compression data. The reconstructed frame still crosses the ordinary
//! canonical decoder and the consumer's certified World and selector checks.
use iroha_data_model::sumeragi_finality::WorldStateRootReferenceV1;
use sha2::{Digest as _, Sha256};
use std::{
    fs::File,
    io::{self, Read as _},
    sync::OnceLock,
};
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
    roots: OnceLock<Option<WorldStateRootReferenceV1>>,
}

impl Dictionary {
    /// Read the configured reference once per installed process. Invalid
    /// or missing optional configuration selects the legacy full response.
    pub fn installed() -> Option<&'static Self> {
        static VALUE: OnceLock<Option<Dictionary>> = OnceLock::new();
        VALUE
            .get_or_init(|| {
                let digest = std::env::var("IROHA_EVIDENCE_DICTIONARY_SHA256").ok()?;
                if digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return None;
                }
                let file = File::open(std::env::var_os("IROHA_EVIDENCE_DICTIONARY_PATH")?).ok()?;
                let metadata = file.metadata().ok()?;
                if !metadata.is_file()
                    || metadata.len() == 0
                    || metadata.len() > MAX_ORIGINAL as u64
                {
                    return None;
                }
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(metadata.len() as usize).ok()?;
                file.take(MAX_ORIGINAL as u64 + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() as u64 != metadata.len()
                    || hex::encode(Sha256::digest(&bytes)) != digest
                {
                    return None;
                }
                Some(Dictionary { digest, bytes, roots: OnceLock::new() })
            })
            .as_ref()
    }

    /// Identify the exact bytes already held by this reader.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Prepare reusable root arithmetic from the locally pinned canonical reference.
    /// An arbitrary compression dictionary continues to work without a World reference.
    pub fn world_root_reference(&self) -> Option<&WorldStateRootReferenceV1> {
        self.roots.get_or_init(|| {
            let original = super::decode_unverified_multisig_execution_evidence_v1(&self.bytes).ok()?;
            WorldStateRootReferenceV1::new(original.world_snapshot).ok()
        }).as_ref()
    }

    /// Encode within the caller's output allowance. A refusal selects full Norito.
    pub fn compress_into(&self, original: &[u8], out: &mut [u8]) -> io::Result<usize> {
        if original.is_empty() || original.len() > MAX_ORIGINAL || out.len() > MAX_ENCODED {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut encoder = zstd::zstd_safe::CCtx::try_create().ok_or(io::ErrorKind::OutOfMemory)?;
        let failure = |_| io::Error::from(io::ErrorKind::InvalidData);
        encoder.set_parameter(CParameter::CompressionLevel(3)).map_err(failure)?;
        encoder.set_parameter(CParameter::WindowLog(26)).map_err(failure)?;
        encoder.set_parameter(CParameter::EnableLongDistanceMatching(true)).map_err(failure)?;
        encoder.set_parameter(CParameter::ContentSizeFlag(true)).map_err(failure)?;
        encoder.set_parameter(CParameter::ChecksumFlag(true)).map_err(failure)?;
        encoder.ref_prefix(&self.bytes).map_err(failure)?;
        encoder.compress2(out, original).map_err(failure)
    }

    /// Restore exactly one bounded frame. Refuse trailing frames, unknown output
    /// sizes and oversized windows before returning allocation to the native parser.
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
        decoder.set_parameter(DParameter::WindowLogMax(26)).map_err(|_| bad())?;
        decoder.ref_prefix(&self.bytes).map_err(|_| bad())?;
        let mut original = Vec::new();
        original
            .try_reserve_exact(size as usize)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let n = decoder.decompress(&mut original, encoded).map_err(|_| bad())?;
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
        let dictionary = Dictionary {
            digest: hex::encode(Sha256::digest(&bytes)),
            bytes: bytes.clone(),
            roots: OnceLock::new(),
        };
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
