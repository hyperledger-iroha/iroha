//! Stream a systematic codeword to a row verifier without retaining the codeword.
use super::{CompactShape, Rs16Error, choose_backend, kernel, prepare};

impl CompactShape {
    /// Exact byte scratch to verify encoded rows: one parity row, plus the terminal
    /// data row only if its payload ends partway through that row.
    pub fn verification_scratch_bytes(self) -> usize {
        let last_payload = self.payload - (self.stripes - 1) * self.k * self.maximum_row;
        let pad = !last_payload.is_multiple_of(self.terminal_row);
        self.row_bytes(0) + if pad { self.terminal_row } else { 0 }
    }

    /// Exact field elements needed to verify encoded rows from a complete payload.
    pub fn verification_scratch_words(self) -> usize {
        self.k * self.m
    }

    /// Re-encode in canonical order, borrowing whole systematic rows from the payload
    /// and reusing scratch for each parity row. Returns false at the first rejected row.
    ///
    /// # Errors
    /// Returns an error for a different payload length, insufficient scratch, or
    /// undefined parity coefficients. Scratch is never a complete codeword output.
    pub fn verify_encoded_rows(
        self,
        payload: &[u8],
        row_scratch: &mut [u8],
        coefficients: &mut [u16],
        mut accept: impl FnMut(usize, &[u8]) -> bool,
    ) -> Result<bool, Rs16Error> {
        if payload.len() != self.payload || row_scratch.len() < self.verification_scratch_bytes() {
            return Err(Rs16Error);
        }
        let coefficients = coefficients
            .get_mut(..self.verification_scratch_words())
            .ok_or(Rs16Error)?;
        prepare(self.k, coefficients)?;
        let backend = choose_backend();
        let (parity, padding) = row_scratch.split_at_mut(self.row_bytes(0));
        for (stripe, data) in payload.chunks(self.k * self.maximum_row).enumerate() {
            let width = self.row_bytes(stripe);
            let parity = &mut parity[..width];
            let base = stripe * (self.k + self.m);
            let full = data.chunks_exact(width);
            let tail = full.remainder();
            let padded = if tail.is_empty() {
                None
            } else {
                let row = &mut padding[..width];
                row[..tail.len()].copy_from_slice(tail);
                row[tail.len()..].fill(0);
                Some(&*row)
            };
            let data_rows = full.chain(padded);
            let mut present = 0;
            for row in data_rows.clone() {
                if !accept(base + present, row) {
                    return Ok(false);
                }
                present += 1;
            }
            // Very short terminal stripes can have entirely zero systematic rows.
            // Verify them, then omit their identically zero terms from the parity sum.
            if present < self.k {
                parity.fill(0);
                for i in present..self.k {
                    if !accept(base + i, parity) {
                        return Ok(false);
                    }
                }
            }
            for (i, weights) in coefficients.chunks_exact(self.k).enumerate() {
                kernel::combine(
                    weights.iter().copied().zip(data_rows.clone()),
                    parity,
                    backend,
                );
                if !accept(base + self.k + i, parity) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::erasure::rs16::reference;

    #[test]
    fn streamed_rows_match_independent_codeword_including_all_terminal_paddings() {
        for (k, m, width) in [(1, 2, 8), (3, 2, 6), (4, 2, 16), (17, 1, 4)] {
            for len in 1..=2 * k * width + 1 {
                let payload = reference::bytes(len as u64, len);
                let original = reference::compact_encode(&payload, k, m, width);
                let shape = CompactShape::new(len, k, m, width).unwrap();
                let mut rows = vec![0xA5; shape.verification_scratch_bytes()];
                let mut coefficients = vec![0x5A; shape.verification_scratch_words()];
                let mut next = 0;
                assert!(
                    shape
                        .verify_encoded_rows(
                            &payload,
                            &mut rows,
                            &mut coefficients,
                            |index, row| {
                                assert_eq!(index, next);
                                next += 1;
                                row == &original[shape.chunk_range(index).unwrap()]
                            }
                        )
                        .unwrap()
                );
                assert_eq!(next, shape.chunk_count());
                for rejected in [0, next / 2, next - 1] {
                    let mut visited = 0;
                    assert!(
                        !shape
                            .verify_encoded_rows(
                                &payload,
                                &mut rows,
                                &mut coefficients,
                                |index, _| {
                                    visited += 1;
                                    index != rejected
                                }
                            )
                            .unwrap()
                    );
                    assert_eq!(visited, rejected + 1);
                }
                let short_rows = rows.len() - 1;
                let short_words = coefficients.len() - 1;
                assert!(
                    shape
                        .verify_encoded_rows(
                            &payload,
                            &mut rows[..short_rows],
                            &mut coefficients,
                            |_, _| true
                        )
                        .is_err()
                );
                assert!(
                    shape
                        .verify_encoded_rows(
                            &payload,
                            &mut rows,
                            &mut coefficients[..short_words],
                            |_, _| true
                        )
                        .is_err()
                );
                assert!(
                    shape
                        .verify_encoded_rows(&payload[1..], &mut rows, &mut coefficients, |_, _| {
                            true
                        })
                        .is_err()
                );
            }
        }
    }
}
