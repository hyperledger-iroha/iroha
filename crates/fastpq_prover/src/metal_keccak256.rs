//! Completed, clearing Metal execution of exact SHA3 absorbed-state continuations.
use super::*;
use crate::keccak_batch::{self, Job, METAL_STATE_WORDS};
const KERNEL: &str = "fastpq_sha3_256_continuations";
static CONTEXT: OnceLock<MetalResult<Context>> = OnceLock::new();
struct Context {
    device: Device,
    queues: QueuePool,
    pipeline: ComputePipelineState,
    quarantine: Mutex<Option<(PooledBuffer, Buffer)>>,
}
struct Layout {
    jobs: u32,
    slices: usize,
    bodies: usize,
    digests: usize,
    scratch: usize,
    total_words: usize,
    payload_bytes: usize,
}
fn layout(count: usize, bytes: usize) -> MetalResult<Layout> {
    if count == 0 || count > keccak_batch::MAX_JOBS || bytes > count * keccak_batch::MAX_BODY_BYTES
    {
        return Err(GpuError::InvalidInput(
            "SHA3 continuation geometry exceeds fixed bounds",
        ));
    }
    // Each device pointer can bind its own region of one shared allocation.
    // A 256-byte boundary satisfies the alignment of every kernel argument.
    const ALIGN_WORDS: usize = 256 / size_of::<u64>();
    let slices = (26 * count).next_multiple_of(ALIGN_WORDS);
    let bodies = (slices + 2 * count).next_multiple_of(ALIGN_WORDS);
    let digests = (bodies + bytes.max(1).div_ceil(8)).next_multiple_of(ALIGN_WORDS);
    let scratch = (digests + 4 * count).next_multiple_of(ALIGN_WORDS);
    Ok(Layout {
        jobs: u32::try_from(count).map_err(|_| GpuError::InvalidInput("SHA3 count exceeds u32"))?,
        slices,
        bodies,
        digests,
        scratch,
        total_words: scratch + METAL_STATE_WORDS * count,
        payload_bytes: bytes,
    })
}
fn build_context() -> MetalResult<Context> {
    let device = select_metal_device().ok_or(GpuError::Unsupported(GpuBackend::Metal))?;
    register_metal_device_hints(&device);
    let library = load_metal_library(&device)?;
    let pipeline = load_pipeline(&device, &library, KERNEL)?;
    let queues = QueuePool::new(&device, resolve_queue_policy(&device))?;
    Ok(Context {
        device,
        queues,
        pipeline,
        quarantine: Mutex::new(None),
    })
}
pub fn hash(jobs: &[Job<'_>], output: &mut [[u8; 32]]) -> MetalResult<()> {
    let _drain = DrainScope::enter(METAL_COMMAND_TIMEOUT);
    ensure_backend_available()?;
    let bytes = keccak_batch::validate(jobs, output.len())
        .map_err(|_| GpuError::InvalidInput("SHA3 exact batch admission failed"))?;
    let shape = layout(jobs.len(), bytes)?;
    let context = CONTEXT
        .get_or_init(build_context)
        .as_ref()
        .map_err(Clone::clone)?;
    let mut quarantine = context.quarantine.lock().map_err(|_| GpuError::Execution {
        backend: GpuBackend::Metal,
        message: "SHA3 dispatch lock poisoned".into(),
    })?;
    if quarantine.is_some() {
        return Err(GpuError::CompletionUncertain {
            backend: GpuBackend::Metal,
        });
    }
    validate_metal_pooled_word_len(&context.device, shape.total_words)?;
    let storage = stage(jobs, &shape)?;
    dispatch(context, &shape, storage, &mut quarantine, |completed| {
        collect(completed, &shape, output)
    })
}

/// Keep the no-copy mapping and its private backing together until the command
/// completes. Only the successful completion path grants access to the arena.
fn dispatch(
    context: &Context,
    shape: &Layout,
    mut storage: PooledBuffer,
    quarantine: &mut Option<(PooledBuffer, Buffer)>,
    publish: impl FnOnce(&PooledBuffer) -> MetalResult<()>,
) -> MetalResult<()> {
    let buffer = shared_pooled_buffer(&context.device, &mut storage)?;
    let (queue, index) = context.queues.select(shape.jobs, 0);
    let ticket = submit_compute(
        queue,
        index,
        &context.pipeline,
        u64::from(shape.jobs),
        None,
        false,
        |encoder| {
            for (binding, words) in [0, shape.bodies, shape.slices, shape.digests, shape.scratch]
                .into_iter()
                .enumerate()
            {
                encoder.set_buffer(
                    binding as u64,
                    Some(&buffer),
                    (words * size_of::<u64>()) as u64,
                );
            }
            encoder.set_bytes(
                5,
                size_of::<u32>() as u64,
                ptr::from_ref(&shape.jobs).cast(),
            );
        },
    )?;
    finish(
        wait_for_ticket(ticket),
        (storage, buffer),
        quarantine,
        |(storage, _)| publish(storage),
    )
}
fn finish<T>(
    completion: MetalResult<()>,
    owner: T,
    quarantine: &mut Option<T>,
    publish: impl FnOnce(&T) -> MetalResult<()>,
) -> MetalResult<()> {
    if let Err(error) = completion {
        if matches!(error, GpuError::CompletionUncertain { .. }) {
            *quarantine = Some(owner);
        }
        return Err(error);
    }
    publish(&owner)
}
fn stage(jobs: &[Job<'_>], shape: &Layout) -> MetalResult<PooledBuffer> {
    if jobs.len() != shape.jobs as usize {
        return Err(GpuError::InvalidInput(
            "SHA3 stage count changed after admission",
        ));
    }
    let mut storage = PooledBuffer::sensitive_zeroed(shape.total_words)?;
    let StagingInputs {
        prefixes,
        slices,
        bodies,
    } = staging_inputs(&mut storage, shape)?;
    let mut remaining = bodies;
    for ((job, prefix), descriptor) in jobs.iter().zip(prefixes).zip(slices) {
        job.prefix().with_absorbed_state_v1(|words, position| {
            prefix[..25].copy_from_slice(words);
            prefix[25] = position as u64;
        });
        let body = job.body();
        let offset = shape.payload_bytes - remaining.len();
        *descriptor = [offset as u64, body.len() as u64];
        let (dest, tail) =
            remaining
                .split_at_mut_checked(body.len())
                .ok_or(GpuError::InvalidInput(
                    "SHA3 byte range exceeds admitted body extent",
                ))?;
        dest.copy_from_slice(body);
        remaining = tail;
    }
    if !remaining.is_empty() {
        return Err(GpuError::InvalidInput(
            "SHA3 staged extent changed after admission",
        ));
    }
    Ok(storage)
}

struct StagingInputs<'a> {
    prefixes: &'a mut [[u64; 26]],
    slices: &'a mut [[u64; 2]],
    bodies: &'a mut [u8],
}

/// Borrow only the three input regions, without their alignment padding.
/// The one ownership check covers the entire batch and precedes Metal mapping.
#[allow(unsafe_code)]
fn staging_inputs<'a>(
    storage: &'a mut PooledBuffer,
    shape: &Layout,
) -> MetalResult<StagingInputs<'a>> {
    let backing = Arc::get_mut(&mut storage.backing).ok_or(GpuError::InvalidInput(
        "SHA3 cannot mutate retained storage",
    ))?;
    const { assert!(size_of::<MetalBufferPage>() == METAL_BUFFER_PAGE_WORDS * size_of::<u64>()) };
    if shape.digests > backing.logical_len
        || shape.digests > mem::size_of_val(backing.pages.as_slice()) / size_of::<u64>()
    {
        return Err(GpuError::InvalidInput(
            "SHA3 input regions exceed shared extent",
        ));
    }
    // SAFETY: the page type holds exactly an array of initialized u64s. The
    // exclusive backing covers this many words. The slice ends before output
    // or scratch, and its borrow ends before the allocation is mapped.
    let inputs = unsafe {
        std::slice::from_raw_parts_mut(backing.pages.as_mut_ptr().cast::<u64>(), shape.digests)
    };
    let (prefix_region, rest) = inputs.split_at_mut(shape.slices);
    let (slice_region, body_region) = rest.split_at_mut(shape.bodies - shape.slices);
    let count = shape.jobs as usize;
    let prefixes = prefix_region[..26 * count].as_chunks_mut::<26>().0;
    let slices = slice_region[..2 * count].as_chunks_mut::<2>().0;
    // SAFETY: u64 permits every bit pattern, and this initialized disjoint
    // region has exactly size_of_val bytes. Expose only the admitted body bytes.
    let body_bytes = unsafe {
        std::slice::from_raw_parts_mut(
            body_region.as_mut_ptr().cast::<u8>(),
            mem::size_of_val(body_region),
        )
    };
    let bodies = &mut body_bytes[..shape.payload_bytes];
    Ok(StagingInputs {
        prefixes,
        slices,
        bodies,
    })
}
fn collect(storage: &PooledBuffer, shape: &Layout, output: &mut [[u8; 32]]) -> MetalResult<()> {
    if output.len() != shape.jobs as usize || storage.len() != shape.total_words {
        return Err(GpuError::InvalidInput(
            "SHA3 completed output count differs",
        ));
    }
    for (index, out) in output.iter_mut().enumerate() {
        // Four consecutive output words are always contained in one page:
        // the digest region is 256-byte aligned and each page is 16 KiB.
        let offset = shape.digests + index * 4;
        let page = &storage.backing.pages[offset / METAL_BUFFER_PAGE_WORDS];
        let start = offset % METAL_BUFFER_PAGE_WORDS;
        for (dest, word) in out
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(&page.words[start..start + 4])
        {
            *dest = word.to_le_bytes();
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use fastpq_isi::keccak256::Sha3_256V1;
    #[test]
    fn layout_and_staging_cover_exact_unaligned_bytes_and_sensitive_owners() {
        assert!(layout(0, 0).is_err());
        assert!(layout(keccak_batch::MAX_JOBS + 1, 0).is_err());
        assert!(layout(1, 8193).is_err());
        let mut prefix = Sha3_256V1::new();
        prefix.update(&[7; 137]);
        let bodies = [
            vec![11; 7],
            vec![13; 8192],
            vec![19; 8192],
            vec![],
            vec![17; 3],
        ];
        let jobs = bodies
            .iter()
            .map(|body| Job::new(&prefix, body))
            .collect::<Vec<_>>();
        let shape = layout(jobs.len(), bodies.iter().map(Vec::len).sum()).unwrap();
        let mut storage = stage(&jobs, &shape).unwrap();
        assert!(storage.backing.sensitive);
        let mut offset = 0;
        for (i, body) in bodies.iter().enumerate() {
            assert_eq!(storage.word(shape.slices + i * 2), offset);
            assert_eq!(storage.word(shape.slices + i * 2 + 1), body.len() as u64);
            assert_eq!(storage.word(i * 26 + 25), 1);
            offset += body.len() as u64;
        }
        let expected = bodies.concat();
        let actual: Vec<_> = storage
            .to_vec()
            .unwrap()
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        let start = shape.bodies * size_of::<u64>();
        assert_eq!(&actual[start..start + expected.len()], expected);
        assert!(actual[start + expected.len()..].iter().all(|b| *b == 0));
        let backing = Arc::get_mut(&mut storage.backing).unwrap();
        backing.wipe_sensitive_pages();
        assert!(
            backing
                .pages
                .iter()
                .flat_map(|p| p.words.iter())
                .all(|&v| v == 0)
        );
    }
    #[test]
    fn staging_borrows_only_logical_inputs_before_device_retention() {
        let shape = layout(1, 3).unwrap();
        let mut storage = PooledBuffer::sensitive_zeroed(shape.total_words).unwrap();
        let retained = storage.backing();
        assert!(staging_inputs(&mut storage, &shape).is_err());
        drop(retained);
        let StagingInputs {
            prefixes,
            slices,
            bodies,
        } = staging_inputs(&mut storage, &shape).unwrap();
        assert_eq!((prefixes.len(), slices.len(), bodies.len()), (1, 1, 3));
        prefixes[0].fill(u64::MAX);
        slices[0].fill(u64::MAX);
        bodies.fill(0xff);
        assert!((26..shape.slices).all(|i| storage.word(i) == 0));
        assert!((shape.slices + 2..shape.bodies).all(|i| storage.word(i) == 0));
        assert_eq!(
            storage.word(shape.bodies).to_ne_bytes(),
            [255, 255, 255, 0, 0, 0, 0, 0]
        );
        assert!((shape.bodies + 1..shape.total_words).all(|i| storage.word(i) == 0));
        let mut short = PooledBuffer::sensitive_zeroed(shape.digests - 1).unwrap();
        assert!(staging_inputs(&mut short, &shape).is_err());
        let mut truncated = PooledBuffer::from_pages(Vec::new(), shape.total_words);
        assert!(staging_inputs(&mut truncated, &shape).is_err());
    }
    #[test]
    fn packed_regions_are_aligned_disjoint_and_covered_by_device_charge() {
        for count in [1, 7, 32, 513, keccak_batch::MAX_JOBS] {
            for bytes in [0, 1, 257 * count, keccak_batch::MAX_BODY_BYTES * count] {
                let shape = layout(count, bytes).unwrap();
                let starts = [0, shape.slices, shape.bodies, shape.digests, shape.scratch];
                let lengths = [
                    26 * count,
                    2 * count,
                    bytes.max(1).div_ceil(8),
                    4 * count,
                    METAL_STATE_WORDS * count,
                ];
                for (i, (&start, &width)) in starts.iter().zip(&lengths).enumerate() {
                    assert_eq!(start * size_of::<u64>() % 256, 0);
                    assert!(
                        start + width <= starts.get(i + 1).copied().unwrap_or(shape.total_words)
                    );
                }
                assert_eq!(shape.total_words - shape.scratch, METAL_STATE_WORDS * count);
                let actual = metal_buffer_page_count(shape.total_words) * METAL_BUFFER_PAGE_BYTES;
                assert!(actual <= keccak_batch::device_payload_bytes(count, bytes).unwrap());
            }
        }
    }
    #[test]
    fn uncertain_completion_retains_owners_without_output_access() {
        let mut quarantine = None;
        let error = GpuError::CompletionUncertain {
            backend: GpuBackend::Metal,
        };
        assert!(
            finish(Err(error), 17, &mut quarantine, |_| panic!(
                "read incomplete output"
            ))
            .is_err()
        );
        assert_eq!(quarantine, Some(17));
    }
    #[test]
    fn completed_error_has_no_quarantine_or_output_access() {
        let mut quarantine = None;
        let error = GpuError::InvalidInput("completed injected failure");
        assert!(
            finish(Err(error), 17, &mut quarantine, |_| panic!(
                "read incomplete output"
            ))
            .is_err()
        );
        assert!(quarantine.is_none());
    }
    #[test]
    #[ignore = "requires the reviewed Metal SHA3 kernel and a real device"]
    fn required_metal_clears_poisoned_scratch_in_partial_threadgroup_and_matches_scalar() {
        let _lane = crate::backend::acquire_gpu_lane();
        crate::keccak_gpu::preflight(crate::Digest384GpuBackendV1::Metal).unwrap();
        let _drain = DrainScope::enter(METAL_COMMAND_TIMEOUT);
        let context = CONTEXT.get().unwrap().as_ref().unwrap();
        let (_, full_group) = dispatch_sizes(&context.pipeline, keccak_batch::MAX_JOBS as u64);
        let count = usize::try_from(full_group.width).unwrap() * 2 + 1;
        assert!(count <= keccak_batch::MAX_JOBS);
        let (groups, width) = dispatch_sizes(&context.pipeline, count as u64);
        assert!(width.width > 1 && groups.width * width.width > count as u64);
        let prefix_lengths = [0, 1, 135, 136, 137, 271];
        let body_lengths = [0, 1, 7, 8, 135, 136, 137, 271, 272, 407, 8192];
        let prefixes: Vec<_> = (0..count)
            .map(|i| {
                let mut state = Sha3_256V1::new();
                state.update(&vec![
                    (i * 37 + 11).to_le_bytes()[0];
                    prefix_lengths[i % prefix_lengths.len()]
                ]);
                state
            })
            .collect();
        let bodies: Vec<_> = (0..count)
            .map(|i| {
                (0..body_lengths[i % body_lengths.len()])
                    .map(|j| (i * 37 + j * 73).to_le_bytes()[0])
                    .collect::<Vec<_>>()
            })
            .collect();
        let jobs: Vec<_> = prefixes
            .iter()
            .zip(&bodies)
            .map(|(prefix, body)| Job::new(prefix, body))
            .collect();
        let mut output = vec![[0x77; 32]; count];
        let shape = layout(count, keccak_batch::validate(&jobs, output.len()).unwrap()).unwrap();
        validate_metal_pooled_word_len(&context.device, shape.total_words).unwrap();
        let mut quarantine = context.quarantine.lock().unwrap();
        assert!(quarantine.is_none());
        let mut storage = stage(&jobs, &shape).unwrap();
        let poison = vec![0xa55a_3cc3_965a_a596; count];
        for lane in 0..METAL_STATE_WORDS {
            storage.copy_from_slice_at(shape.scratch + lane * count, &poison);
        }
        // An odd job count leaves padding after the last transposed state
        // plane. A thread in the final group's inactive tail must not write there.
        let guard_page = shape.total_words / METAL_BUFFER_PAGE_WORDS;
        let guard_word = shape.total_words % METAL_BUFFER_PAGE_WORDS;
        let guard = 0xa5c6_33d3_0f00_ad7e;
        Arc::get_mut(&mut storage.backing).unwrap().pages[guard_page].words[guard_word] = guard;
        dispatch(context, &shape, storage, &mut quarantine, |completed| {
            // Check every active scratch word before the host's clearing owner drops.
            assert!((shape.scratch..shape.total_words).all(|i| completed.word(i) == 0));
            assert_eq!(completed.backing.pages[guard_page].words[guard_word], guard);
            collect(completed, &shape, &mut output)
        })
        .unwrap();
        for (gid, (job, actual)) in jobs.iter().zip(output).enumerate() {
            assert_eq!(actual, job.scalar().into_bytes(), "SHA3 continuation {gid}");
        }
        assert!(quarantine.is_none());
    }
    #[test]
    fn completed_output_is_opaque_little_endian_and_exact() {
        let words = [u64::MAX, 0, 0x0123_4567_89ab_cdef, 0x8000_0000_0000_0000];
        let shape = layout(1, 0).unwrap();
        let mut buffer = PooledBuffer::sensitive_zeroed(shape.total_words).unwrap();
        buffer.copy_from_slice_at(shape.digests, &words);
        let mut output = [[0; 32]; 1];
        collect(&buffer, &shape, &mut output).unwrap();
        assert_eq!(
            output[0].to_vec(),
            words
                .into_iter()
                .flat_map(u64::to_le_bytes)
                .collect::<Vec<_>>()
        );
        assert!(collect(&buffer, &shape, &mut []).is_err());
    }
}
