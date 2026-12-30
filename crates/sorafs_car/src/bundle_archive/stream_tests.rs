use std::cell::Cell;

use super::*;

struct Fragments<'a> {
    bytes: &'a [u8],
    chunk_size: usize,
    position: Cell<usize>,
}

impl<'a> Fragments<'a> {
    fn new(bytes: &'a [u8], chunk_size: usize) -> Self {
        Self {
            bytes,
            chunk_size,
            position: Cell::new(0),
        }
    }
}

impl Read for &Fragments<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let start = self.position.get();
        let count = (self.bytes.len() - start)
            .min(self.chunk_size)
            .min(dst.len());
        dst[..count].copy_from_slice(&self.bytes[start..start + count]);
        self.position.set(start + count);
        Ok(count)
    }
}

fn consume(_entry: &BundleArchiveEntry, payload: &mut dyn Read) -> io::Result<()> {
    io::copy(payload, &mut io::sink()).map(|_| ())
}

#[test]
fn fragmented_input_accepts_the_exact_compressed_limit() {
    let decoded = one_file_tar("service", b"fragmented");
    let archive = gzip(&decoded);
    let mut exact = limits();
    exact.max_compressed_bytes = archive.len() as u64;
    for chunk_size in 1..=7 {
        let source = Fragments::new(&archive, chunk_size);
        let mut payload = Vec::new();
        let summary = visit_gzip_ustar(&source, exact, |_entry, reader| {
            reader.read_to_end(&mut payload)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(payload, b"fragmented");
        assert_eq!(summary.compressed_bytes(), archive.len() as u64);
        assert_eq!(summary.decoded_bytes(), decoded.len() as u64);
    }
}

#[test]
fn exceeding_the_compressed_limit_reads_only_one_extra_byte() {
    let archive = gzip(&one_file_tar("service", b"x"));
    // Put the limit before the footer, leaving more source bytes after the probe.
    let limit = archive.len() - 8;
    let mut small = limits();
    small.max_compressed_bytes = limit as u64;
    for chunk_size in [1, 7, archive.len()] {
        let source = Fragments::new(&archive, chunk_size);
        assert!(visit_gzip_ustar(&source, small, consume).is_err());
        assert_eq!(
            source.position.get(),
            limit + 1,
            "fragment size {chunk_size}"
        );
    }
}

#[test]
fn rejects_trailing_input_on_either_side_of_a_read_boundary() {
    let archive = gzip(&one_file_tar("service", b"x"));
    for tail in [vec![0; 80 * 1024], gzip(&[])] {
        // A read cannot straddle both sides of a chained source. Once the decoder
        // reaches the footer, one extra byte suffices to reject the entire suffix.
        let suffix = Fragments::new(&tail, tail.len());
        let split = archive.as_slice().chain(&suffix);
        assert!(visit_gzip_ustar(split, limits(), consume).is_err());
        assert_eq!(suffix.position.get(), 1);
        let contiguous = [archive.as_slice(), &tail].concat();
        assert!(visit_gzip_ustar(contiguous.as_slice(), limits(), consume).is_err());
    }
}

#[test]
fn payload_visitor_starts_before_the_compressed_source_has_been_consumed() {
    let payload: Vec<u8> = (0_u32..65_536).flat_map(u32::to_le_bytes).collect();
    let archive = gzip(&one_file_tar("service", &payload));
    let source = Fragments::new(&archive, 127);
    let mut large = limits();
    large.max_file_bytes = payload.len() as u64;
    let summary = visit_gzip_ustar(&source, large, |_entry, reader| {
        assert!(source.position.get() < archive.len());
        let mut received = Vec::new();
        reader.read_to_end(&mut received)?;
        assert_eq!(received, payload);
        Ok(())
    })
    .unwrap();
    assert_eq!(summary.compressed_bytes(), archive.len() as u64);
    assert_eq!(summary.file_count(), 1);
}

#[test]
fn an_io_error_after_the_gzip_footer_cannot_stand_in_for_eof() {
    struct FailedSource;
    impl Read for FailedSource {
        fn read(&mut self, _dst: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("lost the compressed source"))
        }
    }
    let archive = gzip(&one_file_tar("service", b"x"));
    let mut exact = limits();
    exact.max_compressed_bytes = archive.len() as u64;
    for archive_limits in [exact, limits()] {
        let source = archive.as_slice().chain(FailedSource);
        assert!(visit_gzip_ustar(source, archive_limits, consume).is_err());
    }
}

#[test]
fn retrying_a_limit_error_does_not_read_more_source_bytes() {
    let source = Fragments::new(b"abcd", 4);
    let mut limited = LimitedArchiveReader::new(&source, 2, "compressed");
    let mut buffer = [0_u8; 4];
    assert_eq!(limited.read(&mut buffer).unwrap(), 2);
    assert_eq!(&buffer[..2], b"ab");
    for _ in 0..2 {
        assert_eq!(limited.read(&mut []).unwrap(), 0);
        assert_eq!(
            limited.read(&mut buffer).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(source.position.get(), 3);
    }
}

#[test]
fn rejects_an_invalid_read_count_before_it_reaches_the_decoder() {
    struct InvalidCount;
    impl Read for InvalidCount {
        fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
            Ok(dst.len() + 1)
        }
    }
    let error = visit_gzip_ustar(InvalidCount, limits(), consume).unwrap_err();
    assert!(error.to_string().contains("more bytes than requested"));
}
