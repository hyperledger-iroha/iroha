//! Compact terminal stripes over the shared RS16 field and row kernels.
//! No signed context, consensus resource cap, custody decision or protocol signature lives here.
//! The caller owns every job buffer. Existing process-wide field tables remain separate.
//! Rows are encoded and decoded in place as little-endian byte rows of the caller's buffers.
#[path = "compact/funded.rs"]
mod funded;
#[path = "compact/line.rs"]
mod line;
pub use funded::{
    CodecAllocationError, Encoded, Reconstructed, encode_funded, reconstruct_funded,
    required_backing_bytes,
};
pub use line::repair_line_into;

use super::{
    Backend, Rs16Error, choose_backend, gf_inv, gf_mul, gf_pow, interpolation_row, kernel, prepare,
    systematic_weights,
};
use std::ops::Range;

/// Checked byte geometry; one stripe has k data rows followed by m parity rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactShape {
    payload: usize,
    k: usize,
    m: usize,
    maximum_row: usize,
    stripes: usize,
    terminal_row: usize,
    chunks: usize,
    encoded: usize,
    workspace: usize,
}
impl CompactShape {
    /// Calculate exact geometry and caller-owned scratch without allocating.
    /// All final data padding is zero; the terminal row is 2*ceil(remaining/(2*k)).
    ///
    /// # Errors
    /// Returns [`Rs16Error`] for an empty payload, invalid row or shard counts,
    /// or geometry whose backing sizes overflow the host's address space.
    pub fn new(payload: usize, k: usize, m: usize, maximum_row: usize) -> Result<Self, Rs16Error> {
        let n = k.checked_add(m).ok_or(Rs16Error)?;
        if payload == 0
            || k == 0
            || m == 0
            || n > u16::MAX as usize
            || maximum_row < 2
            || !maximum_row.is_multiple_of(2)
        {
            return Err(Rs16Error);
        }
        let capacity = k.checked_mul(maximum_row).ok_or(Rs16Error)?;
        let stripes = payload.div_ceil(capacity);
        let remaining = payload - (stripes - 1) * capacity;
        let terminal_row = remaining.div_ceil(2 * k).checked_mul(2).ok_or(Rs16Error)?;
        let chunks = stripes.checked_mul(n).ok_or(Rs16Error)?;
        let encoded = (stripes - 1)
            .checked_mul(maximum_row)
            .and_then(|v| v.checked_add(terminal_row))
            .and_then(|v| v.checked_mul(n))
            .ok_or(Rs16Error)?;
        // k*m parity coefficients and three k-word interpolation vectors. Row bytes
        // already belong to the codeword, including when only a parity row survived.
        let workspace = k.checked_mul(m + 3).ok_or(Rs16Error)?;
        Ok(Self {
            payload,
            k,
            m,
            maximum_row,
            stripes,
            terminal_row,
            chunks,
            encoded,
            workspace,
        })
    }
    /// Number of stripes in this exact compact codeword.
    pub fn stripe_count(self) -> usize {
        self.stripes
    }
    /// Exact row length of the terminal stripe.
    pub fn terminal_row_bytes(self) -> usize {
        self.terminal_row
    }
    /// Canonical original payload length.
    pub fn payload_bytes(self) -> usize {
        self.payload
    }
    /// Exact complete codeword bytes, excluding any wire/authentication metadata.
    pub fn encoded_bytes(self) -> usize {
        self.encoded
    }
    /// Number of ordered chunks.
    pub fn chunk_count(self) -> usize {
        self.chunks
    }
    /// Next canonical chunk index when reading the stripe matrix by column.
    ///
    /// Start at zero. Consecutive chunks of the same stripe are separated by
    /// `stripe_count()` sends, so losing up to `m * stripe_count()` consecutive
    /// chunks costs at most `m` per stripe. All systematic columns precede parity.
    /// Returns `None` after the final chunk or for an out-of-range index.
    pub fn next_interleaved_chunk(self, index: usize) -> Option<usize> {
        let width = self.k + self.m;
        if index < self.chunks - width {
            Some(index + width)
        } else if index < self.chunks - 1 {
            Some(index % width + 1)
        } else {
            None
        }
    }
    /// Exact caller-owned u16 coefficient/index workspace elements, independent of row size.
    pub fn workspace_words(self) -> usize {
        self.workspace
    }
    /// Exact byte range of one row in the complete ordered codeword.
    pub fn chunk_range(self, index: usize) -> Option<Range<usize>> {
        if index >= self.chunks {
            return None;
        }
        let n = self.k + self.m;
        let stripe = index / n;
        let row_bytes = self.row_bytes(stripe);
        let start = stripe * n * self.maximum_row + (index % n) * row_bytes;
        Some(start..start + row_bytes)
    }
    fn row_bytes(self, stripe: usize) -> usize {
        if stripe + 1 == self.stripes {
            self.terminal_row
        } else {
            self.maximum_row
        }
    }
    /// Contiguous codeword bytes of one stripe: its k data rows, then its m parity rows.
    fn stripe_range(self, stripe: usize) -> Range<usize> {
        let n = self.k + self.m;
        let start = stripe * n * self.maximum_row;
        start..start + n * self.row_bytes(stripe)
    }
    /// Encode exact canonical bytes without allocating any per-job backing.
    ///
    /// # Errors
    /// Returns [`Rs16Error`] when input or output lengths differ from this shape,
    /// workspace is too short, or the evaluation points are invalid.
    pub fn encode_into(
        self,
        payload: &[u8],
        codeword: &mut [u8],
        workspace: &mut [u16],
    ) -> Result<(), Rs16Error> {
        self.encode_with_backend(payload, codeword, workspace, choose_backend())
    }
    fn encode_with_backend(
        self,
        payload: &[u8],
        codeword: &mut [u8],
        workspace: &mut [u16],
        backend: Backend,
    ) -> Result<(), Rs16Error> {
        if payload.len() != self.payload
            || codeword.len() != self.encoded
            || workspace.len() < self.workspace
        {
            return Err(Rs16Error);
        }
        let work = Work::new(self, workspace);
        prepare(work.weights, work.parity)?;
        for stripe in 0..self.stripes {
            let row_bytes = self.row_bytes(stripe);
            let (data, parity) =
                codeword[self.stripe_range(stripe)].split_at_mut(self.k * row_bytes);
            let offset = stripe * self.k * self.maximum_row;
            let remaining = (self.payload - offset).min(self.k * row_bytes);
            data[..remaining].copy_from_slice(&payload[offset..offset + remaining]);
            data[remaining..].fill(0);
            encode_parity_rows(self.k, row_bytes, work.parity, data, parity, backend);
        }
        Ok(())
    }
    /// Recover from any k received rows per stripe and check every provided row,
    /// canonical zero padding, and every regenerated row through the caller's
    /// commitment predicate. This predicate must bind the original manifest;
    /// this codec does not authenticate a manifest or choose an authority.
    /// On error, destinations may be partly written and must not be treated as output.
    ///
    /// # Errors
    /// Returns [`Rs16Error`] for incorrect buffer or row lengths, insufficient or
    /// inconsistent received rows, invalid interpolation points, nonzero padding,
    /// or a regenerated row rejected by `verify_original_row`.
    pub fn reconstruct_into(
        self,
        received: &[Option<&[u8]>],
        payload: &mut [u8],
        codeword: &mut [u8],
        workspace: &mut [u16],
        verify_original_row: impl FnMut(usize, &[u8]) -> bool,
    ) -> Result<(), Rs16Error> {
        self.reconstruct_with_backend(
            received,
            payload,
            codeword,
            workspace,
            verify_original_row,
            choose_backend(),
        )
    }
    fn reconstruct_with_backend(
        self,
        received: &[Option<&[u8]>],
        payload: &mut [u8],
        codeword: &mut [u8],
        workspace: &mut [u16],
        mut verify_original_row: impl FnMut(usize, &[u8]) -> bool,
        backend: Backend,
    ) -> Result<(), Rs16Error> {
        if received.len() != self.chunks
            || payload.len() != self.payload
            || codeword.len() != self.encoded
            || workspace.len() < self.workspace
        {
            return Err(Rs16Error);
        }
        let work = Work::new(self, workspace);
        prepare(work.weights, work.parity)?;
        let n = self.k + self.m;
        for stripe in 0..self.stripes {
            let row_bytes = self.row_bytes(stripe);
            let rows = &received[stripe * n..(stripe + 1) * n];
            let mut selected_parity =
                line::select_basis(rows, row_bytes, work.nodes, work.weights, work.coefficients)?;
            let stripe_range = self.stripe_range(stripe);
            let (data, parity) = codeword[stripe_range.clone()].split_at_mut(self.k * row_bytes);
            for (row, output) in data.chunks_exact_mut(row_bytes).enumerate() {
                if let Some(present) = rows[row] {
                    output.copy_from_slice(present);
                } else {
                    interpolation_row(
                        gf_pow(row),
                        work.nodes.iter().copied(),
                        work.weights,
                        work.coefficients,
                    )?;
                    kernel::combine(
                        work.coefficients
                            .iter()
                            .copied()
                            .zip(rows.iter().flatten().copied()),
                        output,
                        backend,
                    );
                }
            }
            for (row, (output, coefficients)) in parity
                .chunks_exact_mut(row_bytes)
                .zip(work.parity.chunks_exact(self.k))
                .enumerate()
            {
                match rows[self.k + row] {
                    Some(present) if selected_parity > 0 => {
                        output.copy_from_slice(present);
                        selected_parity -= 1;
                    }
                    _ => kernel::combine(
                        coefficients
                            .iter()
                            .copied()
                            .zip(data.chunks_exact(row_bytes)),
                        output,
                        backend,
                    ),
                }
            }
            for index in stripe * n..(stripe + 1) * n {
                let row = &codeword[self.chunk_range(index).ok_or(Rs16Error)?];
                if received[index].is_some_and(|received| received != row)
                    || !verify_original_row(index, row)
                {
                    return Err(Rs16Error);
                }
            }
            let offset = stripe * self.k * self.maximum_row;
            let remaining = (self.payload - offset).min(self.k * row_bytes);
            let data = &codeword[stripe_range.start..stripe_range.start + self.k * row_bytes];
            payload[offset..offset + remaining].copy_from_slice(&data[..remaining]);
            if data[remaining..].iter().any(|byte| *byte != 0) {
                return Err(Rs16Error);
            }
        }
        Ok(())
    }
}
/// Weights for the selected nodes after replacing t erased data points with parity points.
/// For a retained data point, remove the t old factors and insert the t new factors in
/// its inverse denominator. Only the t selected parity points need a fresh k-factor
/// product. Including the systematic seed, this costs O(k + k*t) field operations.
fn selected_weights(
    data: &[Option<&[u8]>],
    nodes: &[u16],
    missing: &[u16],
    weights: &mut [u16],
) -> Result<(), Rs16Error> {
    systematic_weights(weights)?;
    let present = data.len() - missing.len();
    let parity_nodes = &nodes[present..];
    for (slot, index) in (0..data.len()).filter(|&i| data[i].is_some()).enumerate() {
        let x = nodes[slot];
        let removed = missing
            .iter()
            .fold(1, |product, node| gf_mul(product, x ^ node));
        let added = parity_nodes
            .iter()
            .fold(1, |product, node| gf_mul(product, x ^ node));
        // slot <= index, so compaction never overwrites an unread systematic weight.
        weights[slot] = gf_mul(
            weights[index],
            gf_mul(removed, gf_inv(added).ok_or(Rs16Error)?),
        );
    }
    for (slot, &x) in nodes.iter().enumerate().skip(present) {
        let denominator = nodes
            .iter()
            .filter(|&&node| node != x)
            .fold(1, |product, node| gf_mul(product, x ^ node));
        weights[slot] = gf_inv(denominator).ok_or(Rs16Error)?;
    }
    Ok(())
}

/// The three k-word slices hold field points, inverse denominators and one output row of coefficients.
struct Work<'a> {
    nodes: &'a mut [u16],
    weights: &'a mut [u16],
    coefficients: &'a mut [u16],
    parity: &'a mut [u16],
}
impl<'a> Work<'a> {
    fn new(shape: CompactShape, workspace: &'a mut [u16]) -> Self {
        let (nodes, rest) = workspace.split_at_mut(shape.k);
        let (weights, rest) = rest.split_at_mut(shape.k);
        let (coefficients, rest) = rest.split_at_mut(shape.k);
        Self {
            nodes,
            weights,
            coefficients,
            parity: &mut rest[..shape.k * shape.m],
        }
    }
}
/// Overwrite each parity row with its coefficient row applied to the stripe's data rows.
fn encode_parity_rows(
    k: usize,
    row_bytes: usize,
    coefficients: &[u16],
    data: &[u8],
    parity: &mut [u8],
    backend: Backend,
) {
    for (output, coefficients) in parity
        .chunks_exact_mut(row_bytes)
        .zip(coefficients.chunks_exact(k))
    {
        kernel::combine(
            coefficients
                .iter()
                .copied()
                .zip(data.chunks_exact(row_bytes)),
            output,
            backend,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{host_backends, reference};
    use super::*;
    /// Recommended consensus layout: 4 data rows, 2 parity rows, 256 KiB maximum rows.
    const ROW: usize = 256 * 1024;
    const MIB: usize = 1024 * 1024;
    #[test]
    fn interleaving_covers_every_column_then_stops() {
        for k in 1..=16 {
            for m in 1..=16 {
                let width = k + m;
                for stripes in [1, 2, 3, 16, 1024 / width] {
                    let shape = CompactShape::new((stripes - 1) * k * 8 + 1, k, m, 8).unwrap();
                    let mut cursor = Some(0);
                    for column in 0..width {
                        for stripe in 0..stripes {
                            let index = stripe * width + column;
                            assert_eq!(cursor, Some(index));
                            cursor = shape.next_interleaved_chunk(index);
                        }
                    }
                    assert_eq!(cursor, None);
                    assert_eq!(shape.next_interleaved_chunk(shape.chunk_count()), None);
                    assert_eq!(shape.next_interleaved_chunk(usize::MAX), None);
                }
            }
        }
    }
    /// `(k, m, maximum row bytes, payload bytes, BLAKE3 of the complete codeword)`, pinned
    /// from the original log/exp and bit-serial SIMD kernels: stripe and row boundaries of the
    /// recommended layout, other protocol shapes, and the extreme 1+16 and 16+1 stripes.
    #[rustfmt::skip]
    const PINNED: &[(usize, usize, usize, usize, &str)] = &[
        (4, 2, ROW, 1, "ea9695e0dd2ca710f83820ebae79f3334e825b3056cf28dcf6db38b3e67a3edb"),
        (4, 2, ROW, 2, "fd8f9e99e0f63ed994c3ccb550ad32091d85d14b2a915375c69ba1bf28f6de4b"),
        (4, 2, ROW, 3, "7abf828827a33314cac1511f0e8e4db86ad384715af74fa6672c5484ed1219fd"),
        (4, 2, ROW, 7, "800ffff8160934ab9a86fd9e764558fd2a265269e3169d8e1e8033e49c1b8fd4"),
        (4, 2, ROW, 8, "63625d7a217619e7f203a3598b635e99966b0763618b49a1cdf2432e6e0917ce"),
        (4, 2, ROW, 9, "6117bf0073e9f8347c2ff57b5a981413c650a7f502d62b2167806ab73ca22808"),
        (4, 2, ROW, 17, "359fb476b127e8701190016f39b93bb94ec98acc72d79f02ca140a6cc608ec35"),
        (4, 2, ROW, 4095, "4e2765f39f4d108d6126afa1628e8965d12f98aa5299bdec998800e276a5976a"),
        (4, 2, ROW, 65536, "4f0018d9347ab4ff80cc804e905c235cebd6e32279351f851fa3c92c7d28d485"),
        (4, 2, ROW, ROW - 1, "0be7b9a0b5cf4f6781ddd9df75e39c14d24867a1625a4a266a5037b3e10ac92b"),
        (4, 2, ROW, MIB - 1, "46660f663c8f90215350133586b2f17cf3b0b6ea48bc9711f20ad48e0ea83286"),
        (4, 2, ROW, MIB, "f491cb1ef1af338be4712d95cba0cf027ca77656534f5815d3594f909300faa2"),
        (4, 2, ROW, MIB + 1, "b4b54f57d566b488c780015c796a3277e03f30dd13cc78a9faf0c330337ddd8c"),
        (4, 2, ROW, 2 * MIB + 12345, "5ca2fa4b1e36f63261852c7b7c70f4fee22b80077e4c6da838a17fe598148ba6"),
        (1, 1, 64, 1, "e5a8ac16dc288784ec830f7f6f2f40be19383cd333a0bdaf58d4a79f3ca2f844"),
        (1, 1, 64, 63, "f23672273e0c3263396273aa22c96d344057ebd658f79e5bebddc00611d10143"),
        (1, 1, 64, 64, "d890a22f14ac41878b29871364f8b1076e8ba476e69530e77ca5423459efa581"),
        (1, 1, 64, 65, "5284261c7f4e4e7c1f01611d893105f521238e5fb2c66c8959e211130532bb5d"),
        (1, 1, 64, 200, "9e12aceb4f272264d158ad9e62abb428de20943799ec21ad1e7a2f50d7caaca9"),
        (3, 3, 64, 5, "2eb73194efccd3a68af1050bfd2a6ae63f69c98a36ccacc80961b873b46b599d"),
        (3, 3, 64, 191, "4a86ce601b32f0cf2c74c9ad28c71d8b46579c8a4fe64dd8e7af968f09d3eae0"),
        (3, 3, 64, 192, "6dd57b5d059407dbf981c7e43b33ed29fd2da88c12f2eea24fbf336178cb7044"),
        (3, 3, 64, 193, "82352d1ba7da9e8bb881e3e7351cee2fea7722228daa1d58175b131edc743103"),
        (3, 3, 64, 1000, "c9b9d069ebaa13c3aa66657eac96950b838cb64e9cd4f121c31aca26bbfc17f8"),
        (16, 16, 64, 1, "dcee14e5565ef5d3f5feb8f240a3f0d1dbd9998a28483020905137af620386e9"),
        (16, 16, 64, 1023, "f652d7d0d9ebbad94457b8a04f04db3da168c75595d3f101737b44e2f8a02f6a"),
        (16, 16, 64, 1024, "d4a58c801d1275e4e85713d089494b25ac720e32abd03337a4fe400ab6a95a69"),
        (16, 16, 64, 1025, "59cda43b9cf2187645398b46f2527b3d3075d45c8376e5f06848c817c1c4fcff"),
        (16, 16, 64, 4093, "37032945bbcca192e427961827db387794e09dee9771d9a17f2009edf80aeff0"),
        (16, 16, ROW, 300_001, "48524f143ef3c281fd557242828301c1729b37c64db349137b9c58998fa082bb"),
        (5, 3, 1000, 4999, "bcec83efa1ddd6bc4957f5c56373bd50b3b54757ccdaa0f41a929ee2c06995c3"),
        (5, 3, 1000, 5001, "618b9ab34cd5827e3c2c6c7f591e645e7be03ff00e811b6f62503744cdbdbf5c"),
        (5, 3, 1000, 12345, "ca82a35618b1e6157606108dcefb70572b5b4f6f8988c7415bb55c45424f30da"),
        (7, 9, 30, 209, "a925f79f87fd55bbe765955665c28a51b07f2612163dd24f5ce95b015e15b0b5"),
        (7, 9, 30, 211, "a33fe52578ed27e371a60d15fee9ab085c512be8df4ebdd333e7e42425f3c30c"),
        (1, 16, 2, 1, "375cd42a94f40a643962cee5ea5e1fa41f61903e9ccde63fe33751c700fb47a0"),
        (1, 16, 2, 3, "4c11fbd645fc5586ca4535f838cbd002f96d678345e912c8e7075c77c20cf55c"),
        (1, 16, 2, 10, "394470a2b00c24a4d3b2846d3de038b6636af65b4aa4cd417ff6474c271e8da5"),
        (16, 1, 2, 31, "5e19b3f06f54e65e44731f7717edfb8029564db7f2a249d3f398be5a6c222047"),
        (16, 1, 2, 33, "8e13b25aa48e934d5bab963d6e88490ffa88d51b88223d0843f20e025135949c"),
        (16, 1, 2, 100, "f38d219132cc5d74536492df3d9041447b955d4181905a9737b4924f71d1933a"),
    ];
    fn pinned_payload(k: usize, m: usize, row: usize, len: usize) -> Vec<u8> {
        let seed = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(len as u64 + 1)
            ^ (k * 1000 + m) as u64
            ^ (row as u64).rotate_left(32);
        reference::bytes(seed, len)
    }
    /// In-place coding requires only coefficient/index scratch, even for full and
    /// multiple maximum-size stripes. Row bytes already belong to the codeword.
    #[test]
    fn workspace_excludes_retired_row_staging() {
        for (k, m, words) in [(1, 1, 4), (4, 2, 20), (16, 16, 304), (4096, 2, 20480)] {
            for row in [2, 64, ROW] {
                for len in [1, k * row - 1, k * row, k * row + 1, 16 * MIB] {
                    let shape = CompactShape::new(len, k, m, row).unwrap();
                    assert_eq!(
                        shape.workspace_words(),
                        words,
                        "{k}+{m} row {row} len {len}"
                    );
                }
            }
        }
    }
    #[test]
    fn sparse_and_all_parity_selections_have_direct_lagrange_denominators() {
        for k in 1..=7 {
            for mask in 1..(1_usize << k) {
                let available: Vec<_> = (0..k)
                    .map(|i| (mask & (1 << i) == 0).then_some(&[][..]))
                    .collect();
                let known = (0..k).filter(|&i| available[i].is_some());
                let erased: Vec<_> = (0..k)
                    .filter(|&i| available[i].is_none())
                    .map(gf_pow)
                    .collect();
                let nodes: Vec<_> = known
                    .chain((0..erased.len()).map(|i| k + 2 * i + 1))
                    .map(gf_pow)
                    .collect();
                let mut weights = vec![0x55a3; k];
                selected_weights(&available, &nodes, &erased, &mut weights).unwrap();
                for (&node, weight) in nodes.iter().zip(weights) {
                    let denominator = nodes
                        .iter()
                        .copied()
                        .filter(|&other| other != node)
                        .fold(1, |product, other| reference::mul(product, node ^ other));
                    assert_eq!(reference::mul(weight, denominator), 1, "k={k}, mask={mask}");
                }
            }
        }
    }

    #[test]
    fn select_basis_preserves_and_refreshes_weights_across_stripes() {
        const K: usize = 4;
        const ROW: [u8; 2] = [0, 0];
        let mut nodes = [0xdead; K];
        let mut weights = [0xbeef; K];
        let mut coefficients = [0xface; K];

        // Sparse data compacts indices 1 and 3 into slots 0 and 1. All-data
        // skips weight preparation. All-parity must then replace those old weights.
        for (available, erased) in [
            ([1_usize, 3, 5, 7], &[0_usize, 2][..]),
            ([0, 1, 2, 3], &[][..]),
            ([4, 5, 6, 7], &[0, 1, 2, 3][..]),
        ] {
            let rows: [Option<&[u8]>; 2 * K] =
                core::array::from_fn(|i| available.contains(&i).then_some(ROW.as_slice()));
            let before_weights = weights;
            let before_coefficients = coefficients;
            let missing = line::select_basis(
                &rows,
                ROW.len(),
                &mut nodes,
                &mut weights,
                &mut coefficients,
            )
            .unwrap();

            assert_eq!(missing, erased.len());
            let point = |i| reference::pow(2, u64::try_from(i).unwrap());
            let points = available.map(point);
            assert_eq!(nodes, points);
            for (&actual, &i) in coefficients.iter().zip(erased) {
                assert_eq!(actual, point(i));
            }

            let expected = points.map(|x| {
                let denominator = points
                    .iter()
                    .copied()
                    .filter(|&y| y != x)
                    .fold(1, |product, y| reference::mul(product, x ^ y));
                reference::inv(denominator)
            });
            if erased.is_empty() {
                assert_eq!(weights, before_weights);
                assert_eq!(coefficients, before_coefficients);
                assert_ne!(weights, expected, "the retained scratch really is stale");
            } else {
                assert_ne!(before_weights, expected);
                assert_eq!(weights, expected);
            }
        }
    }

    /// Every backend writes exactly the reference codeword, whose digest is pinned, over
    /// dirty output and scratch buffers.
    #[test]
    fn compact_codewords_match_reference_and_pinned_digests() {
        for &(k, m, row, len, expected) in PINNED {
            let payload = pinned_payload(k, m, row, len);
            let reference = reference::compact_encode(&payload, k, m, row);
            assert_eq!(
                reference::digest(&reference),
                expected,
                "reference {k}+{m} row {row} len {len}"
            );
            let shape = CompactShape::new(len, k, m, row).unwrap();
            assert_eq!(shape.encoded_bytes(), reference.len());
            let mut workspace = vec![0xA5A5; shape.workspace_words()];
            for backend in host_backends() {
                let mut codeword = vec![0xA5; shape.encoded_bytes()];
                shape
                    .encode_with_backend(&payload, &mut codeword, &mut workspace, backend)
                    .unwrap();
                assert!(
                    codeword == reference,
                    "{backend:?} {k}+{m} row {row} len {len}"
                );
            }
        }
    }
    /// Every pattern of at most m erasures per stripe (rotated across stripes) recovers the
    /// exact payload and codeword on every backend over dirty buffers; m+1 erasures reject.
    #[test]
    fn reconstruct_recovers_every_tolerated_erasure_pattern_on_every_backend() {
        for (k, m, row, lengths) in [
            (1, 1, 64, &[1usize, 64, 65, 129][..]),
            (4, 2, 64, &[1, 7, 255, 256, 257, 1000]),
            (3, 3, 30, &[1, 89, 90, 91, 400]),
            (2, 5, 16, &[1, 31, 32, 33, 100]),
        ] {
            let n = k + m;
            let patterns = (0u32..1 << n)
                .filter(|pattern| pattern.count_ones() as usize <= m)
                .collect::<Vec<_>>();
            for &len in lengths {
                let payload = pinned_payload(k, m, row, len);
                let shape = CompactShape::new(len, k, m, row).unwrap();
                let codeword = reference::compact_encode(&payload, k, m, row);
                let row_of = |index: usize| &codeword[shape.chunk_range(index).unwrap()];
                let mut workspace = vec![0x5A5A; shape.workspace_words()];
                for first in 0..patterns.len() {
                    let received = (0..shape.chunk_count())
                        .map(|index| {
                            let pattern = patterns[(first + index / n) % patterns.len()];
                            (pattern & (1 << (index % n)) == 0).then(|| row_of(index))
                        })
                        .collect::<Vec<_>>();
                    for backend in host_backends() {
                        let mut recovered = vec![0xA5; len];
                        let mut regenerated = vec![0xA5; shape.encoded_bytes()];
                        shape
                            .reconstruct_with_backend(
                                &received,
                                &mut recovered,
                                &mut regenerated,
                                &mut workspace,
                                |index, row| row == row_of(index),
                                backend,
                            )
                            .unwrap();
                        assert!(
                            recovered == payload && regenerated == codeword,
                            "{backend:?} {k}+{m} len {len} pattern {first}"
                        );
                    }
                }
                let received = (0..shape.chunk_count())
                    .map(|index| (index > m).then(|| row_of(index)))
                    .collect::<Vec<_>>();
                for backend in host_backends() {
                    let mut recovered = vec![0; len];
                    let mut regenerated = vec![0; shape.encoded_bytes()];
                    assert!(
                        shape
                            .reconstruct_with_backend(
                                &received,
                                &mut recovered,
                                &mut regenerated,
                                &mut workspace,
                                |_, _| true,
                                backend,
                            )
                            .is_err()
                    );
                }
            }
        }
    }
    #[test]
    fn interleaving_recovers_every_maximum_burst_in_sixteen_stripes() {
        // Same 4+2 geometry as a 16 MiB broadcast, with short rows so every
        // burst alignment can be checked against the independent encoder.
        let len = 15 * 4 * 64 + 17;
        let shape = CompactShape::new(len, 4, 2, 64).unwrap();
        let payload = pinned_payload(4, 2, 64, len);
        let codeword = reference::compact_encode(&payload, 4, 2, 64);
        let mut workspace = vec![0; shape.workspace_words()];
        let mut output = vec![0; codeword.len()];
        let mut recovered = vec![0; len];
        let order: Vec<_> = std::iter::successors(Some(0), |&i| shape.next_interleaved_chunk(i))
            .take(shape.chunk_count() + 1)
            .collect();
        assert_eq!(order.len(), 96);
        let row = |i| &codeword[shape.chunk_range(i).unwrap()];
        for burst in [32, 33] {
            for lost in order.windows(burst) {
                let mut received: Vec<_> = (0..order.len()).map(|i| Some(row(i))).collect();
                for &i in lost {
                    received[i] = None;
                }
                let result = shape.reconstruct_into(
                    &received,
                    &mut recovered,
                    &mut output,
                    &mut workspace,
                    |i, bytes| bytes == row(i),
                );
                assert_eq!(result.is_ok(), burst == 32, "lost {lost:?}");
                if result.is_ok() {
                    assert_eq!(recovered, payload);
                    assert_eq!(output, codeword);
                }
            }
        }
    }
    /// Pseudo-random shapes, lengths and per-stripe erasure patterns: every backend encodes the
    /// reference codeword and reconstructs the payload from any tolerated erasures.
    #[test]
    fn random_shapes_lengths_and_erasures_match_reference_on_every_backend() {
        let mut state = 0xA076_1D64_78BD_642F_u64;
        let mut next = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % bound as u64).expect("bounded")
        };
        for _ in 0..64 {
            let (k, m) = (1 + next(8), 1 + next(8));
            let row = [2, 4, 6, 30, 64, 128, 1000][next(7)];
            let len = 1 + next(3 * k * row);
            let payload = pinned_payload(k, m, row, len);
            let shape = CompactShape::new(len, k, m, row).unwrap();
            let codeword = reference::compact_encode(&payload, k, m, row);
            let mut workspace = vec![0x7777; shape.workspace_words()];
            let n = k + m;
            let mut lost = vec![false; shape.chunk_count()];
            for stripe in 0..shape.stripe_count() {
                for _ in 0..next(m + 1) {
                    lost[stripe * n + next(n)] = true;
                }
            }
            let received = (0..shape.chunk_count())
                .map(|index| (!lost[index]).then(|| &codeword[shape.chunk_range(index).unwrap()]))
                .collect::<Vec<_>>();
            for backend in host_backends() {
                let mut encoded = vec![0x33; shape.encoded_bytes()];
                shape
                    .encode_with_backend(&payload, &mut encoded, &mut workspace, backend)
                    .unwrap();
                assert!(
                    encoded == codeword,
                    "{backend:?} {k}+{m} row {row} len {len}"
                );
                let mut recovered = vec![0x33; len];
                let mut regenerated = vec![0x33; shape.encoded_bytes()];
                shape
                    .reconstruct_with_backend(
                        &received,
                        &mut recovered,
                        &mut regenerated,
                        &mut workspace,
                        |index, row| row == &codeword[shape.chunk_range(index).unwrap()],
                        backend,
                    )
                    .unwrap();
                assert!(
                    recovered == payload && regenerated == codeword,
                    "{backend:?} {k}+{m} row {row} len {len} lost {lost:?}"
                );
            }
        }
    }
    /// The recommended layout decodes full 256 KiB rows: missing data rows, missing parity,
    /// and mixed erasures across a full and a terminal stripe.
    #[test]
    fn recommended_layout_reconstructs_full_rows_on_every_backend() {
        let len = MIB + 4097;
        let payload = pinned_payload(4, 2, ROW, len);
        let shape = CompactShape::new(len, 4, 2, ROW).unwrap();
        assert_eq!(shape.stripe_count(), 2);
        let codeword = reference::compact_encode(&payload, 4, 2, ROW);
        let mut workspace = vec![0; shape.workspace_words()];
        for missing in [[0, 1], [4, 5], [0, 5], [2, 3]] {
            let received = (0..shape.chunk_count())
                .map(|index| {
                    let local = index % 6;
                    let lost = if index < 6 {
                        missing.contains(&local)
                    } else {
                        local == (missing[0] + 1) % 6
                    };
                    (!lost).then(|| &codeword[shape.chunk_range(index).unwrap()])
                })
                .collect::<Vec<_>>();
            for backend in host_backends() {
                let mut recovered = vec![0xA5; len];
                let mut regenerated = vec![0xA5; shape.encoded_bytes()];
                shape
                    .reconstruct_with_backend(
                        &received,
                        &mut recovered,
                        &mut regenerated,
                        &mut workspace,
                        |index, row| row == &codeword[shape.chunk_range(index).unwrap()],
                        backend,
                    )
                    .unwrap();
                assert!(
                    recovered == payload && regenerated == codeword,
                    "{backend:?} missing {missing:?}"
                );
            }
        }
    }
    /// Geometry, buffer, row-length, row-count, consistency and commitment rejections.
    #[test]
    fn encode_and_reconstruct_reject_every_malformed_input_on_every_backend() {
        for invalid in [(0, 4, 2, 64), (1, 0, 2, 64), (1, 4, 0, 64), (1, 4, 2, 0)] {
            let (payload, k, m, row) = invalid;
            assert!(CompactShape::new(payload, k, m, row).is_err());
        }
        assert!(CompactShape::new(1, 4, 2, 63).is_err());
        assert!(CompactShape::new(1, 65_535, 1, 2).is_err());
        assert!(CompactShape::new(1, 65_534, 1, 2).is_ok());
        assert!(CompactShape::new(usize::MAX, 4, 2, usize::MAX - 1).is_err());
        let (k, m, row, len) = (4, 2, 64, 300);
        let payload = pinned_payload(k, m, row, len);
        let shape = CompactShape::new(len, k, m, row).unwrap();
        assert_eq!((shape.stripe_count(), shape.terminal_row_bytes()), (2, 12));
        let codeword = reference::compact_encode(&payload, k, m, row);
        let row_of = |index: usize| &codeword[shape.chunk_range(index).unwrap()];
        let all = (0..shape.chunk_count())
            .map(|index| Some(row_of(index)))
            .collect::<Vec<_>>();
        let words = shape.workspace_words();
        let encoded = codeword.len();
        for backend in host_backends() {
            for (payload_len, out_len, work_len) in [
                (len - 1, encoded, words),
                (len + 1, encoded, words),
                (len, encoded - 1, words),
                (len, encoded + 1, words),
                (len, encoded, words - 1),
            ] {
                let mut payload = payload.clone();
                payload.resize(payload_len, 0);
                let mut out = vec![0; out_len];
                let mut work = vec![0; work_len];
                assert!(
                    shape
                        .encode_with_backend(&payload, &mut out, &mut work, backend)
                        .is_err()
                );
            }
            let attempt = |received: &[Option<&[u8]>],
                           verify: &dyn Fn(usize, &[u8]) -> bool,
                           payload_len: usize,
                           out_len: usize,
                           work_len: usize| {
                let mut recovered = vec![0; payload_len];
                let mut regenerated = vec![0; out_len];
                let mut scratch = vec![0; work_len];
                shape
                    .reconstruct_with_backend(
                        received,
                        &mut recovered,
                        &mut regenerated,
                        &mut scratch,
                        |index, row| verify(index, row),
                        backend,
                    )
                    .map(|()| (recovered, regenerated))
            };
            let honest = |index: usize, row: &[u8]| row == row_of(index);
            assert_eq!(
                attempt(&all, &honest, len, encoded, words).unwrap(),
                (payload.clone(), codeword.clone())
            );
            assert!(attempt(&all[1..], &honest, len, encoded, words).is_err());
            assert!(attempt(&all, &honest, len - 1, encoded, words).is_err());
            assert!(attempt(&all, &honest, len, encoded + 1, words).is_err());
            assert!(attempt(&all, &honest, len, encoded, words - 1).is_err());
            let short = &row_of(7)[..row_of(7).len() - 2];
            let mut malformed = all.clone();
            malformed[7] = Some(short);
            assert!(attempt(&malformed, &honest, len, encoded, words).is_err());
            let mut sparse = all.clone();
            for index in [6, 8, 10] {
                sparse[index] = None;
            }
            assert!(attempt(&sparse, &honest, len, encoded, words).is_err());
            let mut tampered_parity = row_of(5).to_vec();
            tampered_parity[3] ^= 1;
            let mut inconsistent = all.clone();
            inconsistent[5] = Some(&tampered_parity);
            assert!(attempt(&inconsistent, &|_, _| true, len, encoded, words).is_err());
            let mut tampered_data = row_of(0).to_vec();
            tampered_data[0] ^= 0x80;
            let mut forged = all.clone();
            forged[0] = Some(&tampered_data);
            forged[4] = None;
            forged[5] = None;
            assert!(attempt(&forged, &honest, len, encoded, words).is_err());
            let mut missing = all.clone();
            missing[1] = None;
            missing[10] = None;
            assert!(attempt(&missing, &honest, len, encoded, words).is_ok());
            assert!(
                attempt(
                    &missing,
                    &|index, row| index != 10 && honest(index, row),
                    len,
                    encoded,
                    words
                )
                .is_err()
            );
        }
    }
    /// The compact codec and the owned-row API used by Torii and `SoraFS` agree on every stripe.
    #[test]
    fn compact_bytes_match_owned_row_parity_for_each_stripe() {
        for (k, m) in [(1, 1), (3, 3), (4, 2), (16, 16), (17, 2)] {
            for length in [1, 7, 8, 9, 63, 64, 65, 255, 256, 257, 4093] {
                let shape = CompactShape::new(length, k, m, 64).unwrap();
                let payload = (0..length)
                    .map(|i| u8::try_from(i.wrapping_mul(17) % 251).unwrap())
                    .collect::<Vec<_>>();
                let mut out = vec![0; shape.encoded_bytes()];
                let mut workspace = vec![0; shape.workspace_words()];
                shape
                    .encode_with_backend(&payload, &mut out, &mut workspace, Backend::Scalar)
                    .unwrap();
                for stripe in 0..shape.stripes {
                    let row_bytes = shape.row_bytes(stripe);
                    let data = (0..k)
                        .map(|row| {
                            let offset = (stripe * k * 64 + row * row_bytes).min(payload.len());
                            let end = (offset + row_bytes).min(payload.len());
                            super::super::symbols_from_chunk(row_bytes / 2, &payload[offset..end])
                        })
                        .collect::<Vec<_>>();
                    let parity = super::super::encode_parity(&data, m).unwrap();
                    for (row, symbols) in data.iter().chain(&parity).enumerate() {
                        let bytes = symbols
                            .iter()
                            .flat_map(|symbol| symbol.to_le_bytes())
                            .collect::<Vec<_>>();
                        assert_eq!(
                            &out[shape.chunk_range(stripe * (k + m) + row).unwrap()],
                            bytes.as_slice()
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn scalar_and_host_accelerated_boundaries_match_with_erasure_recovery() {
        let accelerated = choose_backend();
        eprintln!("compact host backend: {accelerated:?}");
        for (k, m) in [(1, 1), (4, 2), (16, 16)] {
            for length in [1, 7, 9, 63, 65, 255, 257, 4093, 23572] {
                let shape = CompactShape::new(length, k, m, 256 * 1024).unwrap();
                let original = (0..length)
                    .map(|i| u8::try_from(i % 251).unwrap())
                    .collect::<Vec<_>>();
                let mut scalar = vec![0; shape.encoded_bytes()];
                let mut host = scalar.clone();
                let mut work = vec![0; shape.workspace_words()];
                shape
                    .encode_with_backend(&original, &mut scalar, &mut work, Backend::Scalar)
                    .unwrap();
                shape
                    .encode_with_backend(&original, &mut host, &mut work, accelerated)
                    .unwrap();
                assert_eq!(scalar, host);
                let rows = (0..shape.chunk_count())
                    .map(|index| {
                        if index % (k + m) < m.min(k) {
                            None
                        } else {
                            Some(&scalar[shape.chunk_range(index).unwrap()])
                        }
                    })
                    .collect::<Vec<_>>();
                let mut payload = vec![0; length];
                let mut reconstructed = vec![0; shape.encoded_bytes()];
                for backend in [Backend::Scalar, accelerated] {
                    shape
                        .reconstruct_with_backend(
                            &rows,
                            &mut payload,
                            &mut reconstructed,
                            &mut work,
                            |i, row| row == &scalar[shape.chunk_range(i).unwrap()],
                            backend,
                        )
                        .unwrap();
                    assert_eq!(payload, original);
                    assert_eq!(reconstructed, scalar);
                }
            }
        }
    }
    #[test]
    fn consistent_nonzero_terminal_padding_rejects_even_with_matching_rows() {
        let longer = CompactShape::new(16, 4, 2, 64).unwrap();
        let target = CompactShape::new(9, 4, 2, 64).unwrap();
        assert_eq!(longer.encoded_bytes(), target.encoded_bytes());
        let payload = vec![1; 16];
        let mut codeword = vec![0; longer.encoded_bytes()];
        let mut work = vec![0; longer.workspace_words()];
        longer
            .encode_into(&payload, &mut codeword, &mut work)
            .unwrap();
        let rows = (0..target.chunk_count())
            .map(|i| Some(&codeword[target.chunk_range(i).unwrap()]))
            .collect::<Vec<_>>();
        let mut recovered = vec![0; 9];
        let mut regenerated = vec![0; target.encoded_bytes()];
        assert!(
            target
                .reconstruct_into(
                    &rows,
                    &mut recovered,
                    &mut regenerated,
                    &mut work,
                    |i, row| row == &codeword[target.chunk_range(i).unwrap()]
                )
                .is_err()
        );
    }
}
