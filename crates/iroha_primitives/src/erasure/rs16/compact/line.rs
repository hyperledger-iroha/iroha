//! Interpolate individual coordinates of a padded systematic RS16 line.

use super::{
    Backend, Rs16Error, choose_backend, gf_pow, interpolation_row, kernel, selected_weights,
    systematic_weights,
};

/// Select the first k observations in coordinate order. Only a basis that includes parity
/// needs new interpolation weights for compact reconstruction.
pub(super) fn select_basis(
    rows: &[Option<&[u8]>],
    width: usize,
    nodes: &mut [u16],
    weights: &mut [u16],
    coefficients: &mut [u16],
) -> Result<usize, Rs16Error> {
    let k = nodes.len();
    let mut selected = 0;
    for (index, row) in rows.iter().enumerate() {
        if let Some(bytes) = row {
            if bytes.len() != width {
                return Err(Rs16Error);
            }
            if selected < k {
                nodes[selected] = gf_pow(index);
                selected += 1;
            }
        }
    }
    if selected != k {
        return Err(Rs16Error);
    }
    let mut missing = 0;
    for (index, row) in rows[..k].iter().enumerate() {
        if row.is_none() {
            coefficients[missing] = gf_pow(index);
            missing += 1;
        }
    }
    if missing != 0 {
        selected_weights(&rows[..k], nodes, &coefficients[..missing], weights)?;
    }
    Ok(missing)
}

/// Repair one padded RS16 line with `data_shards` systematic coordinates followed by parity.
///
/// Each entry of `restored` receives one missing shard, in increasing coordinate order.
/// Every row has the same nonzero even width. Supply three `u16` workspace words per data
/// shard. Redundant observations are checked in tiles of at most 4 KiB on the stack.
/// The decoder allocates no row storage.
///
/// The first `data_shards` observations define the interpolation polynomial. Every other
/// supplied coordinate must equal its evaluation. The verifier receives the complete line
/// in coordinate order, including the observations used for interpolation. Use the restored
/// buffers only after success.
///
/// # Errors
/// Returns an error for invalid dimensions or buffers, insufficient observations, inconsistent
/// redundant observations, or a coordinate rejected by the verifier.
pub fn repair_line_into(
    data_shards: usize,
    received: &[Option<&[u8]>],
    restored: &mut [impl AsMut<[u8]>],
    workspace: &mut [u16],
    verify: impl FnMut(usize, &[u8]) -> bool,
) -> Result<(), Rs16Error> {
    repair_with_backend(
        data_shards,
        received,
        restored,
        workspace,
        verify,
        choose_backend(),
    )
}

// Each little-endian symbol is independent across the row. Checking segments uses the
// same interpolation coefficients as checking the whole row and bounds transient storage.
const VERIFY_TILE_BYTES: usize = 4096;

fn matches_evaluation(
    observed: &[u8],
    coefficients: &[u16],
    received: &[Option<&[u8]>],
    backend: Backend,
) -> bool {
    let mut tile = [0_u8; VERIFY_TILE_BYTES];
    for (index, expected) in observed.chunks(VERIFY_TILE_BYTES).enumerate() {
        let start = index * VERIFY_TILE_BYTES;
        let end = start + expected.len();
        let actual = &mut tile[..expected.len()];
        let inputs = received.iter().flatten().map(|bytes| &bytes[start..end]);
        kernel::combine(coefficients.iter().copied().zip(inputs), actual, backend);
        if actual != expected {
            return false;
        }
    }
    true
}

fn repair_with_backend(
    k: usize,
    received: &[Option<&[u8]>],
    restored: &mut [impl AsMut<[u8]>],
    workspace: &mut [u16],
    mut verify: impl FnMut(usize, &[u8]) -> bool,
    backend: Backend,
) -> Result<(), Rs16Error> {
    if k == 0 || k >= received.len() || received.len() > usize::from(u16::MAX) {
        return Err(Rs16Error);
    }
    let present = received.iter().flatten().count();
    let width = received.iter().flatten().next().ok_or(Rs16Error)?.len();
    if present < k
        || width == 0
        || !width.is_multiple_of(2)
        || restored.len() != received.len() - present
        || restored.iter_mut().any(|row| row.as_mut().len() != width)
        || workspace.len() < 3 * k
    {
        return Err(Rs16Error);
    }
    let (nodes, rest) = workspace[..3 * k].split_at_mut(k);
    let (weights, coefficients) = rest.split_at_mut(k);
    if select_basis(received, width, nodes, weights, coefficients)? == 0 {
        systematic_weights(weights)?;
    }

    let mut basis_remaining = k;
    let mut outputs = restored.iter_mut();
    for (position, observed) in received.iter().copied().enumerate() {
        if let Some(bytes) = observed
            && basis_remaining != 0
        {
            basis_remaining -= 1;
            if !verify(position, bytes) {
                return Err(Rs16Error);
            }
            continue;
        }
        interpolation_row(
            gf_pow(position),
            nodes.iter().copied(),
            weights,
            coefficients,
        )?;
        let checked: &[u8] = if let Some(bytes) = observed {
            if !matches_evaluation(bytes, coefficients, received, backend) {
                return Err(Rs16Error);
            }
            bytes
        } else {
            let output = outputs.next().ok_or(Rs16Error)?.as_mut();
            kernel::combine(
                coefficients
                    .iter()
                    .copied()
                    .zip(received.iter().flatten().copied()),
                output,
                backend,
            );
            output
        };
        if !verify(position, checked) {
            return Err(Rs16Error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::super::{host_backends, reference};
    use super::*;

    fn codeword(k: usize, m: usize, width: usize) -> Vec<Vec<u8>> {
        let data: Vec<Vec<u16>> = (0..k)
            .map(|row| {
                (0..width / 2)
                    .map(|i| {
                        let value = (row + 1) * (i + 37) * 173;
                        u16::try_from(value % 65_536).unwrap()
                    })
                    .collect()
            })
            .collect();
        let parity = reference::encode_parity(&data, m);
        data.into_iter()
            .chain(parity)
            .map(|row| row.into_iter().flat_map(u16::to_le_bytes).collect())
            .collect()
    }

    #[test]
    fn every_observation_mask_matches_the_independent_vandermonde_encoder() {
        for (k, m) in [(1, 2), (3, 3), (4, 2)] {
            let width = 70;
            let word = codeword(k, m, width);
            for mask in 0_u32..1 << (k + m) {
                let rows: Vec<_> = word
                    .iter()
                    .enumerate()
                    .map(|(index, row)| (mask & (1 << index) != 0).then_some(row.as_slice()))
                    .collect();
                let present = mask.count_ones() as usize;
                for backend in host_backends() {
                    let mut restored = vec![vec![0xa5; width]; k + m - present];
                    let mut visits = 0;
                    let result = repair_with_backend(
                        k,
                        &rows,
                        &mut restored,
                        &mut vec![0x7a7a; 3 * k],
                        |index, row| {
                            assert_eq!(index, visits);
                            visits += 1;
                            row == word[index]
                        },
                        backend,
                    );
                    if present < k {
                        assert!(result.is_err());
                        assert_eq!(visits, 0);
                    } else {
                        result.unwrap();
                        assert_eq!(visits, k + m);
                        let expected = word
                            .iter()
                            .zip(&rows)
                            .filter_map(|(row, input)| input.is_none().then_some(row));
                        assert!(restored.iter().eq(expected), "mask {mask} on {backend:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn surplus_rows_match_across_tile_edges_and_verify_against_original_commitments() {
        let width = 2 * VERIFY_TILE_BYTES + 2;
        let word = codeword(3, 2, width);
        for backend in host_backends() {
            let mut rows: Vec<_> = word.iter().map(|row| Some(row.as_slice())).collect();
            rows[0] = None; // coordinate three is part of the basis, four is redundant
            let mut restored = [vec![0; width]];
            let mut workspace = [0; 9];
            repair_with_backend(
                3,
                &rows,
                &mut restored,
                &mut workspace,
                |i, bytes| {
                    if let Some(original) = rows[i] {
                        assert!(std::ptr::eq(bytes, original));
                    }
                    bytes == word[i]
                },
                backend,
            )
            .unwrap();
            assert_eq!(restored[0], word[0]);
            for index in [0, 1, 2, 3, 4] {
                assert!(
                    repair_with_backend(
                        3,
                        &rows,
                        &mut restored,
                        &mut workspace,
                        |i, _| i != index,
                        backend
                    )
                    .is_err()
                );
            }
            for byte in [0, VERIFY_TILE_BYTES - 1, VERIFY_TILE_BYTES, width - 1] {
                let mut forged = word[4].clone();
                forged[byte] ^= 1;
                let mut damaged = rows.clone();
                damaged[4] = Some(&forged);
                assert!(
                    repair_with_backend(
                        3,
                        &damaged,
                        &mut restored,
                        &mut workspace,
                        |_, _| true,
                        backend
                    )
                    .is_err()
                );
            }
        }
    }

    #[test]
    fn invalid_geometry_and_buffers_fail_before_any_verifier_or_output_write() {
        fn rejected(k: usize, rows: &[Option<&[u8]>], widths: &[usize], words: usize) {
            let mut restored: Vec<_> = widths.iter().map(|&w| vec![0xa5; w]).collect();
            assert!(
                repair_line_into(k, rows, &mut restored, &mut vec![0; words], |_, _| panic!(
                    "accepted invalid input geometry"
                ))
                .is_err()
            );
            assert!(restored.iter().flatten().all(|&byte| byte == 0xa5));
        }
        let r = Some(&[1, 2][..]);
        rejected(0, &[r, None], &[2], 3);
        rejected(usize::MAX, &[r, None], &[2], 3);
        rejected(2, &[r, r], &[], 6);
        rejected(1, &vec![r; 65_536], &[], 3);
        rejected(1, &[None, None], &[2, 2], 3);
        rejected(2, &[None, r, None], &[2, 2], 6);
        rejected(1, &[Some(&[]), None], &[0], 3);
        rejected(1, &[Some(&[1]), None], &[1], 3);
        rejected(1, &[r, None, Some(&[0, 0, 0, 0])], &[2], 3);
        rejected(1, &[r, None], &[], 3);
        rejected(1, &[r, None], &[1], 3);
        rejected(1, &[r, None], &[2], 2);
    }
}
