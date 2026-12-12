//! The exit's public content allowlist and the client's matching integrity checks.
use super::*;
use sorafs_car::{
    CarBuildPlan,
    multi_fetch::{FetchOptions, MAX_EAGER_PAYLOAD_BYTES},
};
use std::ops::Range;

pub(super) struct PinnedManifest {
    manifest: sorafs_manifest::ManifestV1,
    id: blake3::Hash,
    handle: String,
}
impl PinnedManifest {
    pub(super) fn decode(id: [u8; 32], bytes: &[u8], plan: &CarBuildPlan) -> io::Result<Self> {
        if !ReadRequest::Manifest(id).matches(bytes) {
            return Err(refused());
        }
        let manifest =
            sorafs_manifest::decode_manifest_v1_canonical(bytes).map_err(|_| refused())?;
        let profile = &manifest.chunking;
        let handle = format!("{}.{}@{}", profile.namespace, profile.name, profile.semver);
        let pinned = Self {
            manifest,
            id: blake3::Hash::from_bytes(id),
            handle,
        };
        crate::validate_gateway_manifest_context(plan, &pinned.context(plan))
            .map_err(|_| refused())?;
        Ok(pinned)
    }
    fn context(&self, plan: &CarBuildPlan) -> crate::ManifestVerificationContext<'_> {
        crate::ManifestVerificationContext::new(
            &self.manifest,
            self.id,
            plan.payload_digest,
            self.manifest.content_length,
            plan.chunks.len() as u64,
            &self.handle,
        )
    }
    pub(super) fn verify(&self, plan: &CarBuildPlan, payload: &[u8]) -> io::Result<()> {
        crate::verify_reader_against_manifest(
            plan,
            &mut io::Cursor::new(payload),
            self.context(plan),
        )
        .map_err(|_| refused())?;
        Ok(())
    }
}

/// An immutable public pin admitted by the exit operator. The operator must independently
/// authorize this manifest for public serving before loading its bytes here.
pub struct PublicReadSource {
    id: [u8; 32],
    manifest: Vec<u8>,
    payload: Vec<u8>,
    chunks: BTreeMap<[u8; 32], Range<usize>>,
}

/// A response bound to the exact public pin and object checked by [`PublicReadSource`].
pub struct AuthorizedRead {
    request: ReadRequest,
    bytes: Vec<u8>,
}

impl PublicReadSource {
    /// Verify and index a canonical public manifest and its complete bounded payload.
    /// The pin must come from trusted local state independently of the request.
    ///
    /// # Errors
    /// Refuses inconsistent IDs, invalid plans, oversized objects, or failed manifest,
    /// CAR, chunk, payload and proof-of-retrievability checks.
    pub fn new(
        id: [u8; 32],
        manifest: Vec<u8>,
        plan: &CarBuildPlan,
        payload: Vec<u8>,
    ) -> io::Result<Self> {
        if plan.content_length > MAX_EAGER_PAYLOAD_BYTES
            || payload.len() as u64 != plan.content_length
        {
            return Err(refused());
        }
        FetchOptions::default()
            .validate_plan_limits(plan)
            .map_err(|_| refused())?;
        let geometry = plan.validate().map_err(|_| refused())?;
        if geometry.max_chunk_len() > MAX_READ_BYTES {
            return Err(refused());
        }
        PinnedManifest::decode(id, &manifest, plan)?.verify(plan, &payload)?;
        // Validation above proved exact, contiguous coverage of the owned payload.
        let chunks = plan
            .chunks
            .iter()
            .map(|chunk| {
                let start = chunk.offset as usize;
                (chunk.digest, start..start + chunk.length as usize)
            })
            .collect();
        Ok(Self {
            id,
            manifest,
            payload,
            chunks,
        })
    }

    /// Authorize one exact manifest or a chunk belonging to that manifest.
    ///
    /// # Errors
    /// Rejects foreign pins and missing chunks with the same generic refusal.
    pub fn read(&self, request: ReadRequest) -> io::Result<AuthorizedRead> {
        let bytes = match request {
            ReadRequest::Manifest(id) if id == self.id => &self.manifest[..],
            ReadRequest::Chunk { manifest, digest } if manifest == self.id => {
                let range = self.chunks.get(&digest).ok_or_else(refused)?;
                &self.payload[range.clone()]
            }
            _ => return Err(refused()),
        };
        Ok(AuthorizedRead {
            request,
            bytes: bytes.to_vec(),
        })
    }
}
impl AuthorizedRead {
    pub(super) fn into_bytes(self, request: ReadRequest) -> io::Result<Vec<u8>> {
        if self.request != request || !request.matches(&self.bytes) {
            return Err(refused());
        }
        Ok(self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_chunk_bytes_do_not_authorize_a_different_manifest() {
        let bytes = b"shared chunk".to_vec();
        let digest = *blake3::hash(&bytes).as_bytes();
        let request = ReadRequest::Chunk {
            manifest: [1; 32],
            digest,
        };
        let substituted = ReadRequest::Chunk {
            manifest: [2; 32],
            digest,
        };
        assert!(substituted.matches(&bytes));
        assert!(
            AuthorizedRead { request, bytes }
                .into_bytes(substituted)
                .is_err()
        );
    }
}
