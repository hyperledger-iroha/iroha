//! Bounded parallel DEFLATE for the native Mochi tar stream.

use rayon::prelude::*;
use std::io::{self, Read, Write};
use zlib_rs::{
    Deflate, DeflateFlush, Status, compress_bound,
    crc32::{crc32, crc32_combine},
};

const WINDOW: usize = 32 * 1024;
const CHUNK: usize = 1024 * 1024;
const WORKERS: usize = 4;
const BATCH: usize = WORKERS * CHUNK;

/// Write one gzip member, keeping at most four chunks in flight, regardless of archive size.
pub(super) fn write_archive(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(WORKERS));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .map_err(io::Error::other)?;
    // RFC 1952: DEFLATE, no optional fields or timestamp, maximum compression, unknown OS.
    output.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 255])?;
    let mut batch = Vec::with_capacity(BATCH);
    let mut previous_window = Vec::with_capacity(WINDOW);
    let mut crc = 0;
    let mut size = 0_u32;
    loop {
        batch.clear();
        input.by_ref().take(BATCH as u64).read_to_end(&mut batch)?;
        let fragments: Vec<_> = pool.install(|| {
            batch
                .par_chunks(CHUNK)
                .enumerate()
                .map(|(index, bytes)| {
                    let offset = index * CHUNK;
                    let dictionary = if index == 0 {
                        &previous_window[..]
                    } else {
                        &batch[offset - WINDOW..offset]
                    };
                    deflate_chunk(bytes, dictionary)
                })
                .collect()
        });
        for result in fragments {
            let (fragment, chunk_crc, length) = result?;
            output.write_all(&fragment)?;
            crc = crc32_combine(crc, chunk_crc, u64::from(length));
            size = size.wrapping_add(length); // gzip ISIZE is modulo 2^32.
        }
        if batch.len() < BATCH {
            break;
        }
        previous_window.clear();
        previous_window.extend_from_slice(&batch[BATCH - WINDOW..]);
    }
    // Every fragment ends on a byte boundary. Terminate with a final, empty stored block.
    output.write_all(&[1, 0, 0, 255, 255])?;
    output.write_all(&crc.to_le_bytes())?;
    output.write_all(&size.to_le_bytes())?;
    output.flush()
}

fn deflate_chunk(bytes: &[u8], dictionary: &[u8]) -> io::Result<(Vec<u8>, u32, u32)> {
    let mut deflate = Deflate::new(9, false, 15);
    if !dictionary.is_empty() {
        deflate
            .set_dictionary(dictionary)
            .map_err(|error| io::Error::other(error.as_str()))?;
    }
    // Allow an additional empty stored block for the sync flush. An unused output byte
    // and all input consumed establish that the flush reached the fragment boundary.
    let mut fragment = vec![0; compress_bound(bytes.len()) + 6];
    let status = deflate
        .compress(bytes, &mut fragment, DeflateFlush::SyncFlush)
        .map_err(|error| io::Error::other(error.as_str()))?;
    let written = deflate.total_out() as usize;
    if status != Status::Ok || deflate.total_in() != bytes.len() as u64 || written == fragment.len()
    {
        return Err(io::Error::other(
            "incomplete Mochi archive DEFLATE fragment",
        ));
    }
    fragment.truncate(written);
    Ok((fragment, crc32(0, bytes), bytes.len() as u32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs::File, time::Instant};
    use zlib_rs::{Inflate, InflateFlush};

    #[test]
    fn roundtrips_one_member_across_chunk_and_batch_boundaries() {
        let mut seed = 17_u32;
        let noise: Vec<_> = (0..CHUNK)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        // A full incompressible chunk exercises the maximum-output allocation.
        let (fragment, _, _) = deflate_chunk(&noise, &[]).unwrap();
        assert!(fragment.len() > noise.len());
        // Place repeated bytes within matching distance across each boundary.
        let pattern = &noise[..WINDOW / 2 - 13];
        let input = pattern.repeat((BATCH + CHUNK).div_ceil(pattern.len()));
        // The prefix occurs only in the previous history. Without that history this
        // fragment must store essentially every pseudorandom byte.
        let dictionary = &input[BATCH - WINDOW..BATCH];
        let prefix = &input[BATCH..BATCH + 8192];
        assert!(
            deflate_chunk(prefix, dictionary).unwrap().0.len()
                < deflate_chunk(prefix, &[]).unwrap().0.len() / 8
        );
        for length in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, BATCH, BATCH + CHUNK] {
            let mut encoded = Vec::new();
            write_archive(&input[..length], &mut encoded).unwrap();
            let mut decoder = Inflate::new(true, 31);
            let mut decoded = vec![0; length + 1];
            assert_eq!(
                decoder.decompress(&encoded, &mut decoded, InflateFlush::Finish),
                Ok(Status::StreamEnd)
            );
            assert_eq!(decoder.total_in(), encoded.len() as u64);
            assert_eq!(decoder.total_out(), length as u64);
            assert_eq!(&decoded[..length], &input[..length]);
        }
    }

    #[test]
    fn reports_output_errors_even_after_the_gzip_header() {
        let mut header_only = [0_u8; 10];
        let output = io::Cursor::new(&mut header_only[..]);
        assert_eq!(
            write_archive(&b"some input"[..], output)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WriteZero
        );
    }

    #[test]
    #[ignore = "set MOCHI_BENCH_TAR to an uncompressed native bundle tar file"]
    fn measure_archive_compression() {
        let source = File::open(env::var_os("MOCHI_BENCH_TAR").expect("set MOCHI_BENCH_TAR"))
            .expect("open benchmark input");
        let output = tempfile::tempfile().unwrap();
        let input_bytes = source.metadata().unwrap().len();
        let start = Instant::now();
        write_archive(source, &output).unwrap();
        eprintln!(
            "{input_bytes} tar bytes to {} gzip bytes in {:?}",
            output.metadata().unwrap().len(),
            start.elapsed(),
        );
    }
}
