//! Index chunks in parallel, then choose the correct incoming quote state
//! at each boundary in input order.

use super::{QuoteState, StructIndex, extend_struct_index_scalar};

const CHUNK_BYTES: usize = 256 * 1024;
const MIN_BYTES: usize = 1 << 20;

pub(super) fn min_bytes() -> usize {
    #[cfg(any(test, debug_assertions))]
    {
        static CUTOFF: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
            std::env::var("NORITO_PAR_STAGE1_MIN")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(MIN_BYTES)
        });
        *CUTOFF
    }
    #[cfg(not(any(test, debug_assertions)))]
    MIN_BYTES
}

pub(super) fn build(input: &str) -> Option<StructIndex> {
    let cpus = std::thread::available_parallelism().map_or(2, usize::from);
    build_with_limit(input, cpus * 4)
}

fn build_with_limit(input: &str, limit: usize) -> Option<StructIndex> {
    // Bound the number of tasks by increasing their size. Truncating the
    // list of fixed-size chunks would silently drop the end of the input.
    let step = CHUNK_BYTES.max(input.len().div_ceil(limit));
    build_chunks(input.as_bytes(), step)
}

struct Variant {
    offsets: Vec<u32>,
    end: QuoteState,
}

fn plan(base: usize, bytes: &[u8]) -> [Variant; 3] {
    [QuoteState::Outside, QuoteState::Inside, QuoteState::Escaped].map(|start| {
        let mut offsets = Vec::new();
        let end = extend_struct_index_scalar(bytes, base, &mut offsets, start);
        Variant { offsets, end }
    })
}

fn build_chunks(bytes: &[u8], step: usize) -> Option<StructIndex> {
    // Both iterators preserve input order. Workers borrow the input directly.
    #[cfg(feature = "parallel-stage1-rayon")]
    let parts: Vec<_> = {
        use rayon::prelude::*;
        bytes
            .par_chunks(step)
            .enumerate()
            .map(|(i, chunk)| plan(i * step, chunk))
            .collect()
    };
    #[cfg(not(feature = "parallel-stage1-rayon"))]
    let parts = std::thread::scope(|scope| {
        let workers: Vec<_> = bytes
            .chunks(step)
            .enumerate()
            .map(|(i, chunk)| scope.spawn(move || plan(i * step, chunk)))
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().ok())
            .collect::<Option<Vec<_>>>()
    })?;

    let mut state = QuoteState::Outside;
    let mut offsets = Vec::new();
    for [outside, inside, escaped] in parts {
        let part = match state {
            QuoteState::Outside => outside,
            QuoteState::Inside => inside,
            QuoteState::Escaped => escaped,
        };
        state = part.end;
        offsets.extend(part.offsets);
    }
    Some(StructIndex { offsets })
}

/// Benchmark the normal parallel partitioning strategy.
#[cfg(feature = "bench-internal")]
pub fn build_struct_index_parallel_bench(input: &str) -> StructIndex {
    build(input).unwrap_or_else(|| super::build_struct_index_scalar(input))
}

/// Benchmark parallel indexing with a requested number of chunks.
#[cfg(feature = "bench-internal")]
pub fn build_struct_index_parallel_with_chunks(input: &str, chunks_override: usize) -> StructIndex {
    let step = input.len().div_ceil(chunks_override.max(1)).max(1);
    build_chunks(input.as_bytes(), step).expect("parallel Stage-1 worker failed")
}

#[cfg(test)]
mod tests {
    use super::super::build_struct_index_scalar;
    use super::*;

    #[test]
    fn parallel_stage1_preserves_suffix_when_worker_limit_binds() {
        let input = format!("[\"{}\\\",b\",42]", "a".repeat(4 * CHUNK_BYTES - 3));
        let scalar = build_struct_index_scalar(&input);
        assert_eq!(scalar.offsets.last().copied(), Some(input.len() as u32 - 1));
        assert_eq!(build_with_limit(&input, 4).unwrap().offsets, scalar.offsets);
    }

    #[test]
    fn parallel_stage1_matches_scalar_across_all_chunk_boundaries() {
        for input in [
            "",
            r#"{"s":"雪\\\"x","a":[1,2]}"#,
            r#"["a\\\\",true]"#,
            r#"\"[,":x"#,
        ] {
            let expected = build_struct_index_scalar(input);
            for step in 1..=input.len() + 1 {
                assert_eq!(
                    build_chunks(input.as_bytes(), step).unwrap().offsets,
                    expected.offsets,
                    "input={input:?}, step={step}"
                );
            }
            #[cfg(feature = "bench-internal")]
            {
                assert_eq!(
                    build_struct_index_parallel_bench(input).offsets,
                    expected.offsets
                );
                for chunks in [0, 1, 5] {
                    assert_eq!(
                        build_struct_index_parallel_with_chunks(input, chunks).offsets,
                        expected.offsets
                    );
                }
            }
        }
    }
}
