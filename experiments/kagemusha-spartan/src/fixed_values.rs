//! Immutable public fixed tails. Compiler witnesses stay dense; imported and
//! retained verifiers store only maximal nonzero runs and their literal fields.
use super::Scalar;

#[derive(Clone, Copy, Debug)]
pub(super) struct LiteralSpan {
    pub start: usize,
    pub offset: usize,
    pub len: usize,
}

pub(super) enum FixedValues<F> {
    #[cfg(test)]
    Dense(Vec<F>),
    Runs {
        len: usize,
        spans: Box<[LiteralSpan]>,
        literals: Box<[F]>,
    },
}

impl<F: Scalar> FixedValues<F> {
    pub fn len(&self) -> usize {
        match self {
            #[cfg(test)]
            Self::Dense(values) => values.len(),
            Self::Runs { len, .. } => *len,
        }
    }

    pub fn heap_bytes(&self) -> u128 {
        match self {
            #[cfg(test)]
            Self::Dense(values) => (values.capacity() as u128) * std::mem::size_of::<F>() as u128,
            Self::Runs {
                spans, literals, ..
            } => {
                std::mem::size_of_val(spans.as_ref()) as u128
                    + std::mem::size_of_val(literals.as_ref()) as u128
            }
        }
    }

    #[cfg(test)]
    pub fn compact(self) -> Self {
        let Self::Dense(values) = self else {
            return self;
        };
        let mut spans = Vec::new();
        let mut literals = Vec::new();
        let mut at = 0;
        while at < values.len() {
            if bool::from(values[at].is_zero()) {
                at += 1;
                continue;
            }
            let start = at;
            while at < values.len() && !bool::from(values[at].is_zero()) {
                at += 1;
            }
            spans.push(LiteralSpan {
                start,
                offset: literals.len(),
                len: at - start,
            });
            literals.extend_from_slice(&values[start..at]);
        }
        Self::Runs {
            len: values.len(),
            spans: spans.into_boxed_slice(),
            literals: literals.into_boxed_slice(),
        }
    }

    /// Preserve the existing Circuit API's exact expanded, row-major values.
    pub fn expanded(&self) -> Vec<F> {
        match self {
            #[cfg(test)]
            Self::Dense(values) => values.clone(),
            Self::Runs {
                len,
                spans,
                literals,
            } => {
                let mut values = vec![F::ZERO; *len];
                for span in spans.iter() {
                    values[span.start..span.start + span.len]
                        .copy_from_slice(&literals[span.offset..span.offset + span.len]);
                }
                values
            }
        }
    }

    #[cfg(test)]
    pub fn iter(&self) -> FixedIter<'_, F> {
        FixedIter {
            values: self,
            at: 0,
            span: 0,
        }
    }

    #[cfg(test)]
    pub fn value(&self, at: usize) -> Option<F> {
        if at >= self.len() {
            return None;
        }
        match self {
            #[cfg(test)]
            Self::Dense(values) => Some(values[at]),
            Self::Runs {
                spans, literals, ..
            } => {
                let before = spans.partition_point(|span| span.start <= at);
                if before > 0 {
                    let span = &spans[before - 1];
                    if at - span.start < span.len {
                        return Some(literals[span.offset + at - span.start]);
                    }
                }
                Some(F::ZERO)
            }
        }
    }

    /// Expand a range through its last nonzero public coefficient. A compact
    /// tail can locate the first and last intersecting literal runs directly.
    pub fn nonzero_prefix(&self, range: std::ops::Range<usize>) -> Vec<F> {
        assert!(range.start <= range.end && range.end <= self.len());
        match self {
            #[cfg(test)]
            Self::Dense(values) => {
                let row = &values[range];
                let end = row.iter().rposition(|value| *value != F::ZERO);
                end.map_or_else(Vec::new, |at| row[..=at].to_vec())
            }
            Self::Runs {
                spans, literals, ..
            } => {
                let first = spans.partition_point(|s| s.start + s.len <= range.start);
                let past = spans.partition_point(|s| s.start < range.end);
                let Some(last) = spans[first..past].last() else {
                    return Vec::new();
                };
                let end = range.end.min(last.start + last.len);
                let mut row = vec![F::ZERO; end - range.start];
                for span in &spans[first..past] {
                    let lo = range.start.max(span.start);
                    let hi = end.min(span.start + span.len);
                    let offset = span.offset + (lo - span.start);
                    row[lo - range.start..hi - range.start]
                        .copy_from_slice(&literals[offset..offset + (hi - lo)]);
                }
                row
            }
        }
    }

    /// Visit the same maximal alternating runs used by the existing wire codec.
    pub fn visit_runs<E>(
        &self,
        mut visit: impl FnMut(usize, Option<&[F]>) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            #[cfg(test)]
            Self::Dense(values) => {
                let mut at = 0;
                while at < values.len() {
                    let zero = bool::from(values[at].is_zero());
                    let start = at;
                    at += 1;
                    while at < values.len() && bool::from(values[at].is_zero()) == zero {
                        at += 1;
                    }
                    visit(at - start, (!zero).then_some(&values[start..at]))?;
                }
            }
            Self::Runs {
                len,
                spans,
                literals,
            } => {
                let mut at = 0;
                for span in spans.iter() {
                    if span.start > at {
                        visit(span.start - at, None)?;
                    }
                    visit(
                        span.len,
                        Some(&literals[span.offset..span.offset + span.len]),
                    )?;
                    at = span.start + span.len;
                }
                if at < *len {
                    visit(*len - at, None)?;
                }
            }
        }
        Ok(())
    }

    /// Hash logical canonical fields, never the storage tags. Batch zeros to
    /// avoid allocating their expanded tail or issuing millions of tiny updates.
    pub fn hash_into(&self, h: &mut blake3::Hasher) {
        let mut zeros = [0u8; 8192];
        for field in zeros.chunks_exact_mut(32) {
            field.copy_from_slice(&F::ZERO.to_repr());
        }
        self.visit_runs::<std::convert::Infallible>(|mut count, values| {
            if let Some(values) = values {
                for value in values {
                    h.update(&value.to_repr());
                }
            } else {
                while count > 0 {
                    let fields = count.min(zeros.len() / 32);
                    h.update(&zeros[..fields * 32]);
                    count -= fields;
                }
            }
            Ok(())
        })
        .unwrap();
    }
}

#[cfg(test)]
pub(super) struct FixedIter<'a, F> {
    values: &'a FixedValues<F>,
    at: usize,
    span: usize,
}
#[cfg(test)]
impl<F: Scalar> Iterator for FixedIter<'_, F> {
    type Item = F;
    fn next(&mut self) -> Option<F> {
        if self.at == self.values.len() {
            return None;
        }
        let value = match self.values {
            FixedValues::Dense(values) => values[self.at],
            FixedValues::Runs {
                spans, literals, ..
            } => {
                if self.span < spans.len() && self.at >= spans[self.span].start {
                    let span = &spans[self.span];
                    let value = literals[span.offset + self.at - span.start];
                    if self.at + 1 == span.start + span.len {
                        self.span += 1;
                    }
                    value
                } else {
                    F::ZERO
                }
            }
        };
        self.at += 1;
        Some(value)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.values.len() - self.at;
        (left, Some(left))
    }
}
#[cfg(test)]
impl<F: Scalar> ExactSizeIterator for FixedIter<'_, F> {}

#[cfg(test)]
mod tests {
    use super::*;

    fn check<F: Scalar>() {
        for values in [
            vec![],
            vec![F::ZERO; 4097],
            vec![F::ONE; 4097],
            (0..8193)
                .map(|i| {
                    if i % 3 == 0 {
                        F::from((i + 1) as u64)
                    } else {
                        F::ZERO
                    }
                })
                .collect(),
            vec![F::ZERO, F::from(9), F::ONE, F::ZERO, F::ZERO, F::from(3)],
        ] {
            let mut expected = blake3::Hasher::new();
            for value in &values {
                expected.update(&value.to_repr());
            }
            let dense = FixedValues::Dense(values.clone());
            let check_ranges = |stored: &FixedValues<F>| {
                let cuts = [0, 1, 2, 4, 5, values.len().saturating_sub(1), values.len()];
                for &start in &cuts {
                    for &end in &cuts {
                        if start <= end && end <= values.len() {
                            let mut expected = values[start..end].to_vec();
                            while expected.last() == Some(&F::ZERO) {
                                expected.pop();
                            }
                            assert_eq!(stored.nonzero_prefix(start..end), expected);
                        }
                    }
                }
            };
            check_ranges(&dense);
            let mut dense_hash = blake3::Hasher::new();
            dense.hash_into(&mut dense_hash);
            assert_eq!(expected.finalize(), dense_hash.finalize());
            let compact = dense.compact();
            check_ranges(&compact);
            assert_eq!(compact.expanded(), values);
            assert_eq!(compact.iter().collect::<Vec<_>>(), values);
            for (i, value) in values.iter().enumerate() {
                assert_eq!(compact.value(i), Some(*value));
            }
            assert!(compact.value(values.len()).is_none());
            assert_eq!(compact.iter().len(), values.len());
            let mut compact_hash = blake3::Hasher::new();
            compact.hash_into(&mut compact_hash);
            assert_eq!(
                expected.finalize(),
                compact_hash.finalize(),
                "same logical field preimage"
            );
            let FixedValues::Runs {
                spans, literals, ..
            } = &compact
            else {
                unreachable!()
            };
            assert_eq!(
                compact.heap_bytes(),
                (spans.len() * std::mem::size_of::<LiteralSpan>()
                    + literals.len() * std::mem::size_of::<F>()) as u128
            );
        }
    }

    #[test]
    fn compact_fixed_tails_preserve_values_hashes_and_exact_heap_on_both_fields() {
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }
}
