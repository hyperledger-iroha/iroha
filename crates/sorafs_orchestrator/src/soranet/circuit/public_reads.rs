//! The exit's public content allowlist and the client's matching integrity checks.
use super::*;
use sorafs_car::{
    CarBuildPlan,
    multi_fetch::{FetchOptions, MAX_EAGER_PAYLOAD_BYTES},
};

pub(super) struct PinnedManifest {
    manifest: sorafs_manifest::ManifestV1,
    id: blake3::Hash,
    handle: String,
}
impl PinnedManifest {
    pub(super) fn decode(id: [u8; 32], bytes: &[u8], plan: &CarBuildPlan) -> io::Result<Self> {
        ReadItem::Manifest(id).verify(bytes)?;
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

fn chunk_profile(chunking: &sorafs_manifest::ChunkingProfileV1) -> sorafs_chunker::ChunkProfile {
    sorafs_chunker::ChunkProfile {
        min_size: chunking.min_size as usize,
        target_size: chunking.target_size as usize,
        max_size: chunking.max_size as usize,
        break_mask: chunking.break_mask.into(),
    }
}

/// Combine a canonical manifest and the standalone chunk plan of a single file into
/// the plan that [`super::fetch_private`] checks everything against.
///
/// # Errors
/// Refuses malformed input and a plan that does not belong to the manifest.
pub fn single_file_plan(manifest: &[u8], plan: &[u8]) -> io::Result<CarBuildPlan> {
    let manifest =
        sorafs_manifest::decode_manifest_v1_canonical(manifest).map_err(|_| refused())?;
    let plan = norito::json::from_slice(plan).map_err(|_| refused())?;
    let plan = sorafs_car::fetch_plan::chunk_fetch_plan_from_json(&plan).map_err(|_| refused())?;
    let mut specs = plan.chunk_fetch_specs;
    specs.sort_by_key(|spec| spec.chunk_index);
    if specs
        .iter()
        .enumerate()
        .any(|(i, spec)| spec.chunk_index != i)
    {
        return Err(refused());
    }
    let plan = CarBuildPlan {
        chunk_profile: chunk_profile(&manifest.chunking),
        payload_digest: blake3::Hash::from_bytes(plan.payload_digest),
        content_length: manifest.content_length,
        files: vec![sorafs_car::FilePlan {
            path: Vec::new(),
            first_chunk: 0,
            chunk_count: specs.len(),
            size: manifest.content_length,
        }],
        chunks: specs
            .into_iter()
            .map(|spec| CarChunk {
                offset: spec.offset,
                length: spec.length,
                digest: spec.digest,
            })
            .collect(),
    };
    plan.verify_manifest_metadata(&manifest)
        .map_err(|_| refused())?;
    Ok(plan)
}

/// An immutable public pin admitted by the exit operator. The operator must independently
/// authorize this manifest for public serving before loading its bytes here.
pub struct PublicReadSource {
    id: [u8; 32],
    manifest: Box<[u8]>,
    payload: Box<[u8]>,
}

/// A response bound to the exact public pin and object checked by [`PublicReadSource`].
pub struct AuthorizedRead {
    request: ReadRequest,
    size: usize,
    padded: Vec<u8>,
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
        Ok(Self {
            id,
            // Do not retain spare capacity from the operator's loading buffers.
            manifest: manifest.into_boxed_slice(),
            payload: payload.into_boxed_slice(),
        })
    }

    /// Pin the payload of a single file. Its chunk plan follows from the
    /// manifest's chunker and the bytes.
    ///
    /// # Errors
    /// Refuses a manifest of several files and every failure of [`Self::new`].
    pub fn single_file(id: [u8; 32], manifest: Vec<u8>, payload: Vec<u8>) -> io::Result<Self> {
        ReadItem::Manifest(id).verify(&manifest)?;
        if payload.len() as u64 > MAX_EAGER_PAYLOAD_BYTES {
            return Err(refused());
        }
        let decoded =
            sorafs_manifest::decode_manifest_v1_canonical(&manifest).map_err(|_| refused())?;
        let plan =
            CarBuildPlan::single_file_with_profile(&payload, chunk_profile(&decoded.chunking))
                .map_err(|_| refused())?;
        Self::new(id, manifest, &plan, payload)
    }

    /// Digest of the pinned manifest.
    pub fn id(&self) -> &[u8; 32] {
        &self.id
    }

    /// Bytes held in memory for this pin.
    pub fn retained_bytes(&self) -> usize {
        self.manifest.len() + self.payload.len()
    }

    /// Authorize the exact manifest or a part of its verified payload.
    ///
    /// # Errors
    /// Rejects foreign pins and impossible ranges with the same generic refusal.
    pub fn read(&self, request: ReadRequest) -> io::Result<AuthorizedRead> {
        let bytes = match request {
            ReadRequest::Manifest(id) if id == self.id => &self.manifest[..],
            ReadRequest::Range {
                manifest,
                first_byte,
                length,
            } if manifest == self.id => {
                let start = usize::try_from(first_byte).map_err(|_| refused())?;
                let end = start.checked_add(length as usize).ok_or_else(refused)?;
                self.payload.get(start..end).ok_or_else(refused)?
            }
            _ => return Err(refused()),
        };
        let size = bytes.len();
        let mut padded = request.response_buffer(size, MAX_READ_BYTES)?;
        padded[..size].copy_from_slice(bytes);
        Ok(AuthorizedRead {
            request,
            size,
            padded,
        })
    }
}
impl AuthorizedRead {
    pub(super) fn into_response(self, request: ReadRequest) -> io::Result<(usize, Vec<u8>)> {
        if self.request != request {
            return Err(refused());
        }
        Ok((self.size, self.padded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_authorized_range_never_answers_a_different_request() {
        let bytes = b"shared chunk".to_vec();
        let plan = CarBuildPlan::single_file(&bytes).unwrap();
        let manifest = crate::generated_gateway_tests::payload_manifest(&bytes, &plan);
        let id = *manifest.digest().unwrap().as_bytes();
        let range = |manifest, offset, length| ReadRequest::Range {
            manifest,
            first_byte: offset,
            length,
        };
        let request = range(id, 0, 6);
        let source = PublicReadSource::new(id, manifest.encode().unwrap(), &plan, bytes).unwrap();
        assert_eq!(source.id(), &id);
        for substituted in [range([2; 32], 0, 6), range(id, 6, 6), range(id, 0, 5)] {
            let authorized = source.read(request).unwrap();
            assert!(authorized.into_response(substituted).is_err());
        }
        let (size, response) = source
            .read(request)
            .unwrap()
            .into_response(request)
            .unwrap();
        assert_eq!(&response[..size], b"shared");
        for (offset, length) in [(0, 0), (12, 1), (6, 7), (u64::MAX, 1)] {
            assert!(source.read(range(id, offset, length)).is_err());
        }
    }

    #[test]
    fn a_single_file_pin_and_its_reader_derive_the_same_plan() {
        let payload = vec![0x51; 700_000];
        let plan = CarBuildPlan::single_file(&payload).unwrap();
        assert!(plan.chunks.len() > 1);
        let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &plan);
        let id = *manifest.digest().unwrap().as_bytes();
        let manifest = manifest.encode().unwrap();
        let text = sorafs_car::fetch_plan::chunk_fetch_plan_to_string(&plan).unwrap();
        assert_eq!(
            single_file_plan(&manifest, text.as_bytes()).unwrap(),
            plan,
            "the reader's plan"
        );
        PublicReadSource::single_file(id, manifest.clone(), payload.clone()).unwrap();

        let mut other = payload;
        other[0] ^= 1;
        let foreign = CarBuildPlan::single_file(&other).unwrap();
        let foreign = sorafs_car::fetch_plan::chunk_fetch_plan_to_string(&foreign).unwrap();
        assert!(single_file_plan(&manifest, foreign.as_bytes()).is_err());
        assert!(PublicReadSource::single_file([1; 32], manifest.clone(), other.clone()).is_err());
        assert!(PublicReadSource::single_file(id, manifest, other).is_err());
    }

    #[test]
    fn public_pin_discards_spare_capacity_and_pads_without_growing_the_response() {
        let size = 2 * RESPONSE_BUCKET + 1;
        let mut payload = vec![0x47; size];
        let plan = CarBuildPlan::single_file(&payload).unwrap();
        assert_eq!(plan.chunks.len(), 1);
        let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &plan);
        let id = *manifest.digest().unwrap().as_bytes();
        let mut encoded = manifest.encode().unwrap();
        let encoded_len = encoded.len();
        payload.reserve(4 * RESPONSE_BUCKET);
        encoded.reserve(4 * RESPONSE_BUCKET);
        let source = PublicReadSource::new(id, encoded, &plan, payload).unwrap();
        let request = ReadRequest::Range {
            manifest: id,
            first_byte: 0,
            length: size as u32,
        };
        let (length, bytes) = source
            .read(request)
            .unwrap()
            .into_response(request)
            .unwrap();
        assert_eq!(length, size);
        assert_eq!(bytes.len(), 3 * RESPONSE_BUCKET);
        assert_eq!(bytes.capacity(), bytes.len());
        assert_eq!(&bytes[..size], &*source.payload);
        assert!(bytes[size..].iter().all(|&byte| byte == 0));
        assert_eq!(source.payload.into_vec().capacity(), size);
        assert_eq!(source.manifest.into_vec().capacity(), encoded_len);
    }
}
