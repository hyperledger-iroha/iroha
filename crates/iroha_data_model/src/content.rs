//! Content bundle metadata and chunk records used by the on-chain content lane.
//!
//! A content bundle is a hashed tar archive with a precomputed file index. The
//! hash of the raw tar bytes serves as the bundle identifier and is used as the
//! HTTP `ETag` when serving files through Torii.

use std::{collections::BTreeMap, str};

use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use thiserror::Error;

use crate::{
    account::AccountId,
    da::{
        prelude::DaStripeLayout,
        types::{BlobClass, BlobDigest, RetentionPolicy},
    },
    nexus::{DataSpaceId, LaneId, UniversalAccountId},
    role::RoleId,
};

/// Identifier for a content bundle (`Hash` of the tar archive).
pub type ContentBundleId = Hash;

/// Entry in a content bundle file index.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentFileEntry {
    /// Normalised POSIX path inside the tar archive.
    pub path: String,
    /// Byte offset of the file payload inside the tar archive.
    pub offset: u64,
    /// Length of the file payload in bytes.
    pub length: u64,
    /// Blake2b-256 hash of the file payload.
    #[cfg_attr(feature = "json", norito(with = "crate::json_helpers::fixed_bytes"))]
    pub file_hash: [u8; 32],
}

impl ContentFileEntry {
    /// Returns `true` when the entry represents an empty file.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
}

/// Failure while parsing or indexing a canonical content tar archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ContentArchiveError {
    /// The archive cannot contain even one POSIX tar header.
    #[error("tarball too small to contain header")]
    TooSmall,
    /// Content bundles accept regular files only.
    #[error("only regular files are supported in content bundles")]
    UnsupportedEntryType,
    /// A tar entry did not contain a path.
    #[error("empty path in tar entry")]
    EmptyPath,
    /// A path length could not be represented by the configured limit domain.
    #[error("tar path length overflow")]
    PathLengthOverflow,
    /// A path exceeded the configured byte limit.
    #[error("path exceeds max length ({actual} > {maximum})")]
    PathTooLong {
        /// Actual path length in bytes.
        actual: u32,
        /// Configured maximum path length in bytes.
        maximum: u32,
    },
    /// Header arithmetic exceeded the host address domain.
    #[error("tar header overflow")]
    HeaderOverflow,
    /// A payload length did not fit the host address domain.
    #[error("tar payload size overflow")]
    PayloadSizeOverflow,
    /// Payload offset arithmetic exceeded the host address domain.
    #[error("tar payload overflow")]
    PayloadOverflow,
    /// A declared payload crossed the archive boundary.
    #[error("tar entry exceeds archive length")]
    EntryOutOfBounds,
    /// The archive contained more entries than configured.
    #[error("tarball exceeds maximum file count")]
    TooManyEntries,
    /// No regular file was found before the canonical terminator.
    #[error("content bundle contains no files")]
    EmptyArchive,
    /// The complete archive exceeded the configured byte limit.
    #[error("content tarball exceeds configured size")]
    ArchiveTooLarge,
    /// A tar path field was not UTF-8.
    #[error("tar header field is not utf-8")]
    InvalidPathEncoding,
    /// The octal size field was not UTF-8.
    #[error("tar size field invalid utf-8")]
    InvalidSizeEncoding,
    /// The octal size field was malformed.
    #[error("invalid tar size field")]
    InvalidSize,
    /// Padding arithmetic exceeded the host address domain.
    #[error("tar padding overflow")]
    PaddingOverflow,
}

/// Compute the deterministic hash of a content file index using canonical Norito encoding.
#[must_use]
pub fn hash_index(files: &[ContentFileEntry]) -> [u8; 32] {
    let encoded = Encode::encode(&files.to_vec());
    hash_bytes(&encoded)
}

/// Parse the regular-file index from a bounded POSIX tar archive.
///
/// # Errors
///
/// Returns [`ContentArchiveError`] when the archive is malformed or exceeds any supplied limit.
pub fn parse_tar_index(
    tarball: &[u8],
    max_bundle_bytes: u64,
    max_files: u32,
    max_path_len: u32,
) -> Result<Vec<ContentFileEntry>, ContentArchiveError> {
    const HEADER_LEN: usize = 512;
    if tarball.len() < HEADER_LEN {
        return Err(ContentArchiveError::TooSmall);
    }

    let mut entries = Vec::new();
    let mut offset = 0usize;
    while offset
        .checked_add(HEADER_LEN)
        .is_some_and(|end| end <= tarball.len())
    {
        let header_end = offset
            .checked_add(HEADER_LEN)
            .ok_or(ContentArchiveError::HeaderOverflow)?;
        let header = &tarball[offset..header_end];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }

        let typeflag = header[156];
        if !matches!(typeflag, 0 | b'0') {
            return Err(ContentArchiveError::UnsupportedEntryType);
        }

        let name = parse_tar_string(&header[0..100])?;
        let prefix = parse_tar_string(&header[345..500])?;
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if path.is_empty() {
            return Err(ContentArchiveError::EmptyPath);
        }
        let path_len =
            u32::try_from(path.len()).map_err(|_| ContentArchiveError::PathLengthOverflow)?;
        if path_len > max_path_len {
            return Err(ContentArchiveError::PathTooLong {
                actual: path_len,
                maximum: max_path_len,
            });
        }

        let size = parse_tar_size(&header[124..136])?;
        let data_start = offset
            .checked_add(HEADER_LEN)
            .ok_or(ContentArchiveError::HeaderOverflow)?;
        let size_usize =
            usize::try_from(size).map_err(|_| ContentArchiveError::PayloadSizeOverflow)?;
        let data_end = data_start
            .checked_add(size_usize)
            .ok_or(ContentArchiveError::PayloadOverflow)?;
        if data_end > tarball.len() {
            return Err(ContentArchiveError::EntryOutOfBounds);
        }

        let payload_offset =
            u64::try_from(data_start).map_err(|_| ContentArchiveError::PayloadSizeOverflow)?;
        entries.push(ContentFileEntry {
            path,
            offset: payload_offset,
            length: size,
            file_hash: hash_bytes(&tarball[data_start..data_end]),
        });
        let entry_count =
            u32::try_from(entries.len()).map_err(|_| ContentArchiveError::TooManyEntries)?;
        if entry_count > max_files {
            return Err(ContentArchiveError::TooManyEntries);
        }

        let blocks = size_usize
            .checked_add(HEADER_LEN - 1)
            .ok_or(ContentArchiveError::PaddingOverflow)?
            / HEADER_LEN;
        let padding = blocks
            .checked_mul(HEADER_LEN)
            .ok_or(ContentArchiveError::PaddingOverflow)?;
        offset = data_start
            .checked_add(padding)
            .ok_or(ContentArchiveError::PaddingOverflow)?;
    }

    if entries.is_empty() {
        return Err(ContentArchiveError::EmptyArchive);
    }
    let archive_len =
        u64::try_from(tarball.len()).map_err(|_| ContentArchiveError::ArchiveTooLarge)?;
    if archive_len > max_bundle_bytes {
        return Err(ContentArchiveError::ArchiveTooLarge);
    }
    Ok(entries)
}

fn parse_tar_string(bytes: &[u8]) -> Result<String, ContentArchiveError> {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    str::from_utf8(&bytes[..end])
        .map_err(|_| ContentArchiveError::InvalidPathEncoding)
        .map(str::trim)
        .map(ToOwned::to_owned)
}

fn parse_tar_size(bytes: &[u8]) -> Result<u64, ContentArchiveError> {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_digit() && *byte != b' ')
        .unwrap_or(bytes.len());
    let size = str::from_utf8(&bytes[..end])
        .map_err(|_| ContentArchiveError::InvalidSizeEncoding)?
        .trim();
    u64::from_str_radix(size, 8).map_err(|_| ContentArchiveError::InvalidSize)
}

fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let hash = Hash::new(bytes);
    let mut output = [0u8; 32];
    output.copy_from_slice(hash.as_ref());
    output
}

/// Cache policy applied when serving bundle files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentCachePolicy {
    /// Maximum cache lifetime in seconds (used for Cache-Control max-age).
    pub max_age_seconds: u32,
    /// Whether the bundle is immutable (adds the `immutable` directive).
    pub immutable: bool,
}

impl ContentCachePolicy {
    /// Build the Cache-Control directive string.
    #[must_use]
    pub fn cache_control_value(&self) -> String {
        if self.immutable {
            format!("public, max-age={}, immutable", self.max_age_seconds)
        } else {
            format!("public, max-age={}", self.max_age_seconds)
        }
    }
}

/// Authentication/authorisation guard for bundle reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[norito(tag = "mode", content = "value")]
pub enum ContentAuthMode {
    /// Bundle is publicly readable.
    Public,
    /// Readers must hold the specified role.
    RoleGate(RoleId),
    /// Readers must present the bound UAID.
    Sponsor(UniversalAccountId),
}

/// Bundle-level manifest describing cache/auth/placement metadata.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentBundleManifest {
    /// Stable identifier of the tar archive (BLAKE2b-256).
    pub bundle_id: ContentBundleId,
    /// Deterministic hash of the file index (Norito encoding of [`ContentFileEntry`] list).
    #[cfg_attr(feature = "json", norito(with = "crate::json_helpers::fixed_bytes"))]
    pub index_hash: [u8; 32],
    /// Dataspace the bundle is scoped to.
    pub dataspace: DataSpaceId,
    /// Lane that owns the bundle.
    pub lane: LaneId,
    /// Semantic blob class used for DA policy selection.
    pub blob_class: BlobClass,
    /// Retention policy negotiated for the bundle.
    pub retention: RetentionPolicy,
    /// Cache policy applied by the gateway.
    pub cache: ContentCachePolicy,
    /// Authentication/authorisation policy for reads.
    pub auth: ContentAuthMode,
    /// Erasure layout negotiated for the bundle (used for DA proof sampling).
    #[norito(default)]
    pub stripe_layout: DaStripeLayout,
    /// Optional MIME overrides per file path.
    pub mime_overrides: BTreeMap<String, String>,
}

/// Metadata and chunk layout for a published content bundle.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentBundleRecord {
    /// Stable identifier derived from the tar bytes.
    pub bundle_id: ContentBundleId,
    /// Web manifest attached to the bundle.
    pub manifest: ContentBundleManifest,
    /// Total length of the tar archive in bytes.
    pub total_bytes: u64,
    /// Chunk size used when ingesting the tar archive.
    pub chunk_size: u32,
    /// Ordered list of chunk hashes (BLAKE3-256).
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::vec")
    )]
    pub chunk_hashes: Vec<[u8; 32]>,
    /// Merkle-style root derived from the ordered chunk hashes.
    #[norito(default)]
    #[cfg_attr(feature = "json", norito(with = "crate::json_helpers::fixed_bytes"))]
    pub chunk_root: [u8; 32],
    /// Erasure layout used when chunking the tarball.
    #[norito(default)]
    pub stripe_layout: DaStripeLayout,
    /// Optional PDP/IPA commitment tied to the bundle payload.
    #[norito(default)]
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::base64_vec::option")
    )]
    pub pdp_commitment: Option<Vec<u8>>,
    /// File index entries (offsets relative to the tar archive start).
    pub files: Vec<ContentFileEntry>,
    /// Account that submitted the bundle.
    pub created_by: AccountId,
    /// Block height recorded at creation.
    pub created_height: u64,
    /// Optional block height when the bundle expires.
    pub expires_at_height: Option<u64>,
}

/// Chunk payload stored in the content lane store with a reference counter.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentChunk {
    /// Raw chunk bytes (at most `chunk_size` bytes).
    pub data: Vec<u8>,
    /// Number of bundles referencing this chunk.
    pub refcount: u32,
}

impl ContentChunk {
    /// Create a new chunk with a refcount of 1.
    #[must_use]
    pub fn new(data: Vec<u8>) -> Self {
        Self { data, refcount: 1 }
    }

    /// Increment the refcount safely.
    pub fn inc(&mut self) {
        self.refcount = self.refcount.saturating_add(1);
    }

    /// Decrement the refcount and return `true` when the chunk should be removed.
    #[must_use]
    pub fn dec_and_should_prune(&mut self) -> bool {
        if self.refcount == 0 {
            return true;
        }
        self.refcount -= 1;
        self.refcount == 0
    }
}

/// Range of bytes served for a content file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentRange {
    /// Inclusive start offset (bytes) within the file.
    pub start: u64,
    /// Inclusive end offset (bytes) within the file.
    pub end: u64,
}

/// Receipt attached to content responses carrying DA evidence and served range metadata.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ContentDaReceipt {
    /// Identifier of the bundle that contained the served file.
    pub bundle_id: ContentBundleId,
    /// File path inside the bundle.
    pub path: String,
    /// Blake2b-256 hash of the served file payload.
    #[cfg_attr(feature = "json", norito(with = "crate::json_helpers::fixed_bytes"))]
    pub file_hash: [u8; 32],
    /// Bytes returned to the caller (range-aware).
    pub served_bytes: u64,
    /// Optional byte range served to the caller.
    #[norito(default)]
    pub range: Option<ContentRange>,
    /// Merkle-style root of the bundle chunk hashes (PoR/IPA input).
    pub chunk_root: BlobDigest,
    /// Erasure layout used for the bundle.
    pub stripe_layout: DaStripeLayout,
    /// Optional PDP/IPA commitment derived from the bundle payload.
    #[norito(default)]
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::base64_vec::option")
    )]
    pub pdp_commitment: Option<Vec<u8>>,
    /// Unix timestamp when the receipt was produced.
    pub served_at_unix: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_entry(path: &str, payload: &[u8]) -> Vec<u8> {
        const HEADER_LEN: usize = 512;
        let mut archive = vec![0u8; HEADER_LEN];
        archive[..path.len()].copy_from_slice(path.as_bytes());
        let size = format!("{:0>11o}\0", payload.len());
        archive[124..124 + size.len()].copy_from_slice(size.as_bytes());
        archive[156] = b'0';
        archive.extend_from_slice(payload);
        let padding = (HEADER_LEN - payload.len() % HEADER_LEN) % HEADER_LEN;
        archive.resize(archive.len() + padding + HEADER_LEN * 2, 0);
        archive
    }

    #[test]
    fn parse_tar_index_preserves_canonical_offsets_and_hashes() {
        let payload = b"hello content";
        let archive = tar_entry("index.html", payload);
        let archive_len = u64::try_from(archive.len()).expect("archive length fits in u64");
        let entries = parse_tar_index(&archive, archive_len, 1, 100).expect("canonical archive");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "index.html");
        assert_eq!(entries[0].offset, 512);
        assert_eq!(
            entries[0].length,
            u64::try_from(payload.len()).expect("payload length fits in u64")
        );
        assert_eq!(entries[0].file_hash, hash_bytes(payload));
    }

    #[test]
    fn parse_tar_index_enforces_each_external_limit() {
        let archive = tar_entry("index.html", b"payload");
        let archive_len = u64::try_from(archive.len()).expect("archive length fits in u64");
        assert_eq!(
            parse_tar_index(&archive, archive_len - 1, 1, 100),
            Err(ContentArchiveError::ArchiveTooLarge)
        );
        assert_eq!(
            parse_tar_index(&archive, archive_len, 0, 100),
            Err(ContentArchiveError::TooManyEntries)
        );
        assert_eq!(
            parse_tar_index(&archive, archive_len, 1, 3),
            Err(ContentArchiveError::PathTooLong {
                actual: 10,
                maximum: 3,
            })
        );
    }

    #[test]
    fn hash_index_is_order_sensitive_and_stable() {
        let first = parse_tar_index(&tar_entry("a", b"one"), 2_048, 1, 100).expect("first index");
        let second = parse_tar_index(&tar_entry("b", b"two"), 2_048, 1, 100).expect("second index");
        let ordered = [first[0].clone(), second[0].clone()];
        let reversed = [second[0].clone(), first[0].clone()];

        assert_eq!(hash_index(&ordered), hash_index(&ordered));
        assert_ne!(hash_index(&ordered), hash_index(&reversed));
    }
}

/// Re-export commonly used content types.
pub mod prelude {
    pub use super::{
        ContentArchiveError, ContentAuthMode, ContentBundleId, ContentBundleManifest,
        ContentBundleRecord, ContentCachePolicy, ContentChunk, ContentDaReceipt, ContentFileEntry,
        ContentRange, hash_index, parse_tar_index,
    };
}
