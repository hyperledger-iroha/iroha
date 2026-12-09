//! Sequential reads of fixed-width canonical journal records.

use std::io::{self, Read};

use super::{BlockHeader, Hash, HashOf};

/// Decode the identical canonical record for both positional and sequential reads.
pub(super) fn decode_hash(bytes: [u8; Hash::LENGTH]) -> io::Result<HashOf<BlockHeader>> {
    if bytes[Hash::LENGTH - 1] & 1 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "block hash journal entry lacks the canonical marker bit",
        ));
    }
    Ok(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)))
}

/// Maximum bytes in a scan read, independent of the chain height.
pub(super) const BATCH_BYTES: usize = 8 * 1024;

/// Read exactly the requested records, including a partial final batch. A point
/// lookup reads only its own record, and never allocates a scan buffer on the heap.
pub(super) fn read_records<const WIDTH: usize>(
    reader: &mut impl Read,
    mut count: usize,
    mut visit: impl FnMut(&[u8; WIDTH]) -> io::Result<()>,
) -> io::Result<()> {
    const { assert!(WIDTH > 0 && WIDTH <= BATCH_BYTES) };
    if count == 1 {
        let mut record = [0; WIDTH];
        reader.read_exact(&mut record)?;
        return visit(&record);
    }
    let mut buffer = [0; BATCH_BYTES];
    while count > 0 {
        let records = count.min(BATCH_BYTES / WIDTH);
        let batch = &mut buffer[..records * WIDTH];
        reader.read_exact(batch)?;
        for record in batch.as_chunks::<WIDTH>().0 {
            visit(record)?;
        }
        count -= records;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exact_windows_in_order_without_consuming_the_suffix() {
        let bytes: Vec<u8> = (0_u8..=255).cycle().take(3 * BATCH_BYTES).collect();
        for count in [0, 1, 255, 256, 257, 512, 513] {
            let mut input = &bytes[..];
            let mut records = 0;
            read_records(&mut input, count, |record: &[u8; 32]| {
                let offset = records * 32;
                assert_eq!(record, &bytes[offset..offset + 32]);
                records += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(records, count);
            assert_eq!(input, &bytes[count * 32..]);
        }
    }

    #[test]
    fn batches_large_scans_and_requests_only_the_last_partial_window() {
        #[derive(Default)]
        struct Requests(Vec<usize>);
        impl Read for Requests {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.push(buf.len());
                buf.fill(0x7f);
                Ok(buf.len())
            }
        }
        let mut input = Requests::default();
        read_records(&mut input, 100_000, |_: &[u8; 16]| Ok(())).unwrap();
        assert_eq!(input.0.len(), 196);
        assert_eq!(input.0[195], 2560);
        assert!(input.0[..195].iter().all(|n| *n == BATCH_BYTES));
        input.0.clear();
        read_records(&mut input, 100_000, |_: &[u8; 32]| Ok(())).unwrap();
        assert_eq!(input.0.len(), 391);
        assert_eq!(input.0[390], 5120);
        assert!(input.0[..390].iter().all(|n| *n == BATCH_BYTES));
    }

    #[test]
    fn propagates_short_reads_and_invalid_records() {
        let bytes = [0; BATCH_BYTES + 15];
        assert_eq!(
            read_records(&mut &bytes[..], BATCH_BYTES / 16 + 1, |_: &[u8; 16]| Ok(()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        let mut leaves = 0;
        let error = read_records(&mut &bytes[..], 8, |_: &[u8; 32]| {
            leaves += 1;
            if leaves == 4 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(leaves, 4);
    }
}
