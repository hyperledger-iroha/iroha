//! Reserve a single bounded capability for adjacent chunks. Every individual digest and
//! receipt remains bound to its original location in the object.
use super::*;
use crate::FilePlan;

/// One scheduler-selected range. Only the scheduler may construct its exact geometry.
#[derive(Clone, Debug)]
pub struct CarRangeRequest {
    pub(crate) plan: CarBuildPlan,
    pub(crate) total: u64,
}
impl CarRangeRequest {
    /// Number of consecutive payload bytes starting at the first requested chunk.
    #[must_use]
    pub fn length(&self) -> u64 {
        self.plan.content_length
    }
}

const MAX_RANGE_BYTES: u32 = 8 * 1024 * 1024;
pub(super) const MAX_RANGE_CHUNKS: usize = 32;

pub(super) fn select(
    plan: &CarBuildPlan,
    specs: &[ChunkFetchSpec],
    first: &ChunkFetchSpec,
    state: &ProviderState,
    available: usize,
    now: Instant,
) -> Option<CarRangeRequest> {
    let start = first.chunk_index;
    let file =
        plan.files
            .get(plan.files.partition_point(|file| {
                file.first_chunk.saturating_add(file.chunk_count) <= start
            }))?;
    let end = file
        .first_chunk
        .checked_add(file.chunk_count)?
        .min(start.saturating_add(MAX_RANGE_CHUNKS));
    if end <= start + 1 {
        return None;
    }
    let mut aggregate = first.clone();
    let mut count = 1;
    for next in specs.get(start + 1..end)? {
        let Some(length) = aggregate.length.checked_add(next.length) else {
            break;
        };
        let bytes = u64::from(length);
        if length > MAX_RANGE_BYTES
            || length as usize > available
            || first.offset.checked_add(u64::from(aggregate.length)) != Some(next.offset)
            || provider_can_serve_chunk(&state.config, next).is_err()
            || state.rate_window.ready_at(bytes, now) > now
            || state
                .burst_limit
                .is_some_and(|limit| state.bytes_inflight.saturating_add(bytes) > limit)
        {
            break;
        }
        aggregate.length = length;
        if provider_can_serve_chunk(&state.config, &aggregate).is_err() {
            aggregate.length -= next.length;
            break;
        }
        count += 1;
    }
    if count < 2 {
        return None;
    }
    let mut chunks = plan.chunks[start..start + count].to_vec();
    for chunk in &mut chunks {
        chunk.offset = chunk.offset.checked_sub(first.offset)?;
    }
    let length = u64::from(aggregate.length);
    Some(CarRangeRequest {
        total: plan.content_length,
        plan: CarBuildPlan {
            chunk_profile: plan.chunk_profile,
            // The canonical layout size depends on chunk geometry. The transport fills this
            // aggregate from the received payload and verifies every preselected chunk digest.
            payload_digest: blake3::Hash::from([0; 32]),
            content_length: length,
            chunks,
            files: vec![FilePlan {
                path: Vec::new(),
                first_chunk: 0,
                chunk_count: count,
                size: length,
            }],
        },
    })
}

/// Do not deliver any part of a response until the complete reservation has verified.
pub(super) fn verify(
    specs: &[ChunkFetchSpec],
    response: ChunkResponse,
    options: &FetchOptions,
) -> Result<Vec<Vec<u8>>, ChunkVerificationError> {
    if let [spec] = specs {
        verify_chunk(spec, &response, options)?;
        return Ok(vec![response.bytes]);
    }
    let expected = specs.iter().map(|s| s.length).sum::<u32>();
    if response.bytes.len() != expected as usize {
        return Err(ChunkVerificationError::LengthMismatch {
            expected,
            actual: response.bytes.len(),
        });
    }
    let mut data = response.bytes;
    let mut chunks = Vec::with_capacity(specs.len());
    for spec in specs.iter().rev() {
        let chunk = ChunkResponse::new(data.split_off(data.len() - spec.length as usize));
        verify_chunk(spec, &chunk, options)?;
        chunks.push(chunk.bytes);
    }
    chunks.reverse();
    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reservations_fit_buffer_and_quota_and_retry_without_partial_delivery() {
        let payload = Arc::new(vec![
            0x5a;
            3 * sorafs_chunker::ChunkProfile::DEFAULT.max_size + 17
        ]);
        let plan = CarBuildPlan::single_file(&payload).unwrap();
        let specs = plan.try_chunk_fetch_specs().unwrap();
        let window = (specs[0].length + specs[1].length) as usize;
        let mut metadata = ProviderMetadata::new();
        metadata.range_capability = Some(RangeCapability {
            max_chunk_span: u32::MAX,
            min_granularity: 1,
            supports_sparse_offsets: true,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        metadata.stream_budget = Some(StreamBudget {
            max_in_flight: 1,
            max_bytes_per_sec: window as u64,
            burst_bytes: None,
        });
        let state = ProviderState::new(FetchProvider::new("bounded").with_metadata(metadata));
        let now = Instant::now();
        assert!(select(&plan, &specs, &specs[0], &state, window - 1, now).is_none());
        assert_eq!(
            select(&plan, &specs, &specs[0], &state, usize::MAX, now)
                .unwrap()
                .length(),
            window as u64
        );
        let source = payload.clone();
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = received.clone();
        let outcome = fetch_plan_parallel_with_observer(
            &plan,
            [FetchProvider::new("alpha")],
            move |request| {
                let source = source.clone();
                async move {
                    let start = request.spec.offset as usize;
                    let len = request
                        .car_range
                        .as_ref()
                        .map_or(request.spec.length as usize, |range| {
                            range.length() as usize
                        });
                    let mut bytes = source[start..start + len].to_vec();
                    if start == 0 && request.attempt == 1 {
                        assert_eq!(len, window);
                        bytes[len - 1] ^= 1;
                    }
                    Ok::<_, std::io::Error>(ChunkResponse::new(bytes))
                }
            },
            FetchOptions {
                coalesce_car_ranges: true,
                global_parallel_limit: Some(1),
                max_buffered_bytes: window,
                ..Default::default()
            },
            move |delivery: ChunkDelivery<'_>| {
                observed.lock().unwrap().extend_from_slice(delivery.bytes);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome.peak_buffered_bytes, window);
        assert_eq!(outcome.chunk_receipts[0].attempts, 2);
        assert_eq!(outcome.chunk_receipts[1].attempts, 2);
        assert_eq!(outcome.chunk_receipts[2].attempts, 1);
        assert_eq!(received.lock().unwrap().as_slice(), payload.as_slice());
    }
}
