//! `ConvertToVOLE` for one small-VOLE instance (FAEST v3.0 section 6).
//!
//! Instance `i` has `N = 2^d` leaf seeds. Leaf `j` is expanded to the string
//! `r_j = PRG(sd_j, iv, i + 2^31; bits)` and the strings are folded level by level:
//! `v_c` is the sum of the entries at odd positions of level `c`, and the next
//! level holds the sums of neighbouring pairs. The last remaining entry is `u`.
//! Equivalently `u = sum_j r_j` and `v_c = sum_{j : bit c of j is 1} r_j`.
//!
//! The fold is done in one pass over the leaves. Four neighbouring leaves are
//! expanded together and leave their first two levels in one pass over the four
//! strings; the sum of a group then climbs a stack of partial sums, one per level
//! above. The working memory ([`Workspace`]) is `(d + 2) * ceil(bits / 8)` bytes
//! for `d >= 2` whatever `N` is, and no leaf string is kept.
//!
//! The verifier knows every seed but `sd_Delta`. It runs the same fold on the
//! reordered list `r'_0 = 0`, `r'_j = r_{j xor Delta}`, which yields
//! `q_c = v_c + Delta_c * u` ([`convert_to_vole_hidden`]).
//!
//! The order of operations depends on the leaf position and on the public hidden
//! index only. Seeds, strings and sums are secret on the prover's side; the
//! working buffers are erased when their owner drops them.

use zeroize::Zeroizing;

use super::{
    Input, VoleError,
    bits::{FourStrings, merge_four, xor_into},
    check_length, product,
};
use crate::{
    bavc::BavcError,
    params::{IV_BYTES, VoleParams},
    prg::prg,
};

/// Tweak of the generator of small-VOLE instance 0; instance `i` uses
/// `SMALL_VOLE_TWEAK + i`.
pub const SMALL_VOLE_TWEAK: u32 = 1 << 31;

/// Leaves expanded together, and the levels their merge completes.
const GROUP: usize = 4;
const GROUP_LEVELS: usize = 2;

/// The working buffers of the fold: the strings of one group of leaves and the
/// partial sums of the levels above it. One set serves every instance of a row.
/// **Secret** on the prover's side; erased on drop.
pub(super) struct Workspace {
    strings: Zeroizing<Vec<u8>>,
    stack: Zeroizing<Vec<u8>>,
}

impl Workspace {
    /// Buffers for instances of depth at most `depth` and strings of `bits` bits.
    pub(super) fn new(depth: usize, bits: usize) -> Result<Self, VoleError> {
        let width = bits.div_ceil(8);
        let buffer = |count| {
            let len = product("fold buffers", count, width)?;
            Ok::<_, VoleError>(Zeroizing::new(vec![0u8; len]))
        };
        Ok(Self {
            strings: buffer(GROUP)?,
            stack: buffer(depth.saturating_sub(GROUP_LEVELS))?,
        })
    }

    /// `u` of the last fold: the sum of all its strings, in the first
    /// `ceil(bits / 8)` bytes.
    fn sum(&self, width: usize) -> &[u8] {
        &self.strings[..width]
    }
}

/// The public sizes of one instance.
struct Instance {
    depth: usize,
    leaves: usize,
    lb: usize,
    width: usize,
    tweak: u32,
}

impl Instance {
    fn new(
        params: &VoleParams,
        instance: usize,
        seeds: usize,
        bits: usize,
        columns: usize,
    ) -> Result<Self, VoleError> {
        let out_of_range = VoleError::InstanceOutOfRange {
            instance,
            tau: params.tau(),
        };
        let depth = params.depth(instance).ok_or(out_of_range)?;
        let leaves = params.leaves_of(instance).ok_or(out_of_range)?;
        let offset = u32::try_from(instance).map_err(|_| out_of_range)?;
        let tweak = SMALL_VOLE_TWEAK.checked_add(offset).ok_or(out_of_range)?;
        let lb = params.lambda().bytes();
        let width = bits.div_ceil(8);
        check_length(Input::Seeds, product("leaf seeds", leaves, lb)?, seeds)?;
        check_length(
            Input::Columns,
            product("small-VOLE columns", depth, width)?,
            columns,
        )?;
        Ok(Self {
            depth,
            leaves,
            lb,
            width,
            tweak,
        })
    }

    /// Fold the leaves into `columns`; the last remaining entry is left in
    /// [`Workspace::sum`].
    ///
    /// With `hidden = Some(Delta)` the leaf at position 0 is zero and position
    /// `j >= 1` reads seed slot `j xor Delta`, so slot `Delta` is never read.
    fn fold(
        &self,
        iv: &[u8; IV_BYTES],
        seeds: &[u8],
        hidden: Option<usize>,
        bits: usize,
        columns: &mut [u8],
        workspace: &mut Workspace,
    ) -> Result<(), VoleError> {
        let width = self.width;
        columns.fill(0);
        if width == 0 {
            return Ok(());
        }
        // An instance of depth one has a single pair of leaves.
        let (group, group_levels) = if self.depth >= GROUP_LEVELS {
            (GROUP, GROUP_LEVELS)
        } else {
            (2, 1)
        };
        let Workspace { strings, stack } = workspace;
        let expand = |leaf: usize, string: &mut [u8]| {
            if hidden.is_some() && leaf == 0 {
                string.fill(0);
                return Ok(());
            }
            let slot = leaf ^ hidden.unwrap_or(0);
            let seed = &seeds[slot * self.lb..(slot + 1) * self.lb];
            prg(seed, iv, self.tweak, bits, string)
        };
        for first in (0..self.leaves).step_by(group) {
            let (current, others) = strings.split_at_mut(width);
            expand(first, current)?;
            for (leaf, string) in (first + 1..first + group).zip(others.chunks_exact_mut(width)) {
                expand(leaf, string)?;
            }
            let (levels, above) = columns.split_at_mut(group_levels * width);
            if group_levels == GROUP_LEVELS {
                let (one, rest) = others.split_at(width);
                let (two, three) = rest.split_at(width);
                let (level_0, level_1) = levels.split_at_mut(width);
                merge_four(FourStrings {
                    sum: &mut *current,
                    others: [one, two, three],
                    level_0,
                    level_1,
                });
            } else {
                xor_into(levels, &others[..width]);
                xor_into(current, &others[..width]);
            }
            // `current` is entry `first >> level` of the level above the group. While
            // that index is odd it is added to the column of the level and merged
            // with its left neighbour, which waits on the stack.
            let mut index = first / group;
            for (column, left) in above
                .chunks_exact_mut(width)
                .zip(stack.chunks_exact_mut(width))
            {
                if index & 1 == 0 {
                    left.copy_from_slice(current);
                    break;
                }
                xor_into(column, current);
                xor_into(current, left);
                index >>= 1;
            }
        }
        Ok(())
    }
}

/// The prover's `ConvertToVOLE` for instance `instance`: from all `N_i` leaf seeds
/// to `u` and the `d_i` columns `v_0 || ... || v_{d_i - 1}`.
///
/// `seeds` is `sd_{i,0} || ... || sd_{i,N_i - 1}` (`lambda / 8` bytes each, as
/// [`crate::bavc::Commitment::seeds`] returns them). Every string has `bits` bits
/// in `ceil(bits / 8)` bytes with the unused high bits of the last byte zero.
/// Everything here is secret.
///
/// # Errors
/// * [`VoleError::InstanceOutOfRange`] unless `instance < tau`;
/// * [`VoleError::InvalidLength`] unless `seeds` is `N_i * lambda / 8` bytes, `u`
///   is `ceil(bits / 8)` bytes and `v` is `d_i * ceil(bits / 8)` bytes.
pub fn convert_to_vole(
    params: &VoleParams,
    instance: usize,
    iv: &[u8; IV_BYTES],
    seeds: &[u8],
    bits: usize,
    u: &mut [u8],
    v: &mut [u8],
) -> Result<(), VoleError> {
    let mut workspace = Workspace::new(params.d0(), bits)?;
    convert_in(params, instance, iv, seeds, bits, u, v, &mut workspace)
}

/// [`convert_to_vole`] in the buffers of `workspace`, which was made for `bits` and
/// at least the depth of the instance.
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the public conversion and its working memory"
)]
pub(super) fn convert_in(
    params: &VoleParams,
    instance: usize,
    iv: &[u8; IV_BYTES],
    seeds: &[u8],
    bits: usize,
    u: &mut [u8],
    v: &mut [u8],
    workspace: &mut Workspace,
) -> Result<(), VoleError> {
    let shape = Instance::new(params, instance, seeds.len(), bits, v.len())?;
    check_length(Input::SmallVoleU, shape.width, u.len())?;
    shape.fold(iv, seeds, None, bits, v, workspace)?;
    u.copy_from_slice(workspace.sum(shape.width));
    Ok(())
}

/// The verifier's `ConvertToVOLE` for instance `instance`: from the `N_i - 1`
/// revealed leaf seeds and the hidden index `Delta_i` to the `d_i` columns
/// `q_0 || ... || q_{d_i - 1}` with `q_c = v_c + Delta_{i,c} * u_i`.
///
/// `seeds` holds all `N_i` slots in index order, as
/// [`crate::bavc::Reconstruction::seeds`] returns them; slot `hidden` is never
/// read. Everything here is public.
///
/// # Errors
/// * [`VoleError::InstanceOutOfRange`] unless `instance < tau`;
/// * [`VoleError::InvalidLength`] unless `seeds` is `N_i * lambda / 8` bytes and `q`
///   is `d_i * ceil(bits / 8)` bytes;
/// * [`BavcError::IndexOutOfRange`] (wrapped) unless `hidden < N_i`.
pub fn convert_to_vole_hidden(
    params: &VoleParams,
    instance: usize,
    iv: &[u8; IV_BYTES],
    seeds: &[u8],
    hidden: u16,
    bits: usize,
    q: &mut [u8],
) -> Result<(), VoleError> {
    let mut workspace = Workspace::new(params.d0(), bits)?;
    convert_hidden_in(params, instance, iv, seeds, hidden, bits, q, &mut workspace)
}

/// [`convert_to_vole_hidden`] in the buffers of `workspace`, which was made for
/// `bits` and at least the depth of the instance.
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the public conversion and its working memory"
)]
pub(super) fn convert_hidden_in(
    params: &VoleParams,
    instance: usize,
    iv: &[u8; IV_BYTES],
    seeds: &[u8],
    hidden: u16,
    bits: usize,
    q: &mut [u8],
    workspace: &mut Workspace,
) -> Result<(), VoleError> {
    let shape = Instance::new(params, instance, seeds.len(), bits, q.len())?;
    let index = usize::from(hidden);
    if index >= shape.leaves {
        return Err(BavcError::IndexOutOfRange {
            vector: instance,
            index,
            leaves: shape.leaves,
        }
        .into());
    }
    shape.fold(iv, seeds, Some(index), bits, q, workspace)
}

#[cfg(test)]
mod tests {
    use zeroize::ZeroizeOnDrop;

    use super::*;
    use crate::{
        params::{FAEST_128F, FAEST_EM_192S, SecurityLevel},
        prg::prg,
    };

    const IV: [u8; 16] = [7; 16];

    fn seeds(params: &VoleParams, instance: usize) -> Vec<u8> {
        let len = params.leaves_of(instance).expect("instance") * params.lambda().bytes();
        // No two seeds of an instance are equal: equal strings cancel in the sums.
        (0..len)
            .map(|index| {
                let position = u32::try_from(index + (instance << 20)).expect("small");
                let mixed = position.wrapping_mul(0x9e37_79b1);
                (mixed ^ (mixed >> 15))
                    .wrapping_mul(0x2c1b_3c6d)
                    .to_be_bytes()[0]
            })
            .collect()
    }

    /// The definition, level by level, on a list of strings.
    fn by_definition(mut list: Vec<Vec<u8>>, depth: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut columns = Vec::new();
        for _ in 0..depth {
            let mut column = vec![0u8; list[0].len()];
            let mut next = Vec::new();
            for pair in list.chunks(2) {
                for (slot, byte) in column.iter_mut().zip(&pair[1]) {
                    *slot ^= *byte;
                }
                next.push(pair[0].iter().zip(&pair[1]).map(|(a, b)| a ^ b).collect());
            }
            columns.push(column);
            list = next;
        }
        (list.remove(0), columns)
    }

    fn strings(params: &VoleParams, instance: usize, seeds: &[u8], bits: usize) -> Vec<Vec<u8>> {
        let tweak = SMALL_VOLE_TWEAK + u32::try_from(instance).expect("small");
        seeds
            .chunks(params.lambda().bytes())
            .map(|seed| {
                let mut out = vec![0u8; bits.div_ceil(8)];
                prg(seed, &IV, tweak, bits, &mut out).expect("valid call");
                out
            })
            .collect()
    }

    #[test]
    fn the_streamed_fold_is_the_level_by_level_definition() {
        for (params, bits) in [(*FAEST_128F.vole(), 173usize), (*FAEST_EM_192S.vole(), 64)] {
            for instance in [0, params.tau() - 1] {
                let depth = params.depth(instance).expect("instance");
                let width = bits.div_ceil(8);
                let seeds = seeds(&params, instance);
                let (want_u, want_v) =
                    by_definition(strings(&params, instance, &seeds, bits), depth);
                let mut u = vec![0xffu8; width];
                let mut v = vec![0xffu8; depth * width];
                convert_to_vole(&params, instance, &IV, &seeds, bits, &mut u, &mut v)
                    .expect("valid call");
                assert_eq!(u, want_u);
                assert_eq!(v, want_v.concat());
                // The unused bits of the last byte are zero.
                if !bits.is_multiple_of(8) {
                    let spare = 0xffu8 << (bits % 8);
                    assert_eq!(u[width - 1] & spare, 0);
                    assert!(v.chunks(width).all(|column| column[width - 1] & spare == 0));
                }
            }
        }
    }

    #[test]
    fn every_fold_buffer_erases_itself() {
        fn erases_on_drop<T: ZeroizeOnDrop>(_: &T) {}
        let Workspace { strings, stack } = Workspace::new(5, 173).expect("small");
        assert_eq!((strings.len(), stack.len()), (4 * 22, 3 * 22));
        erases_on_drop(&strings);
        erases_on_drop(&stack);
    }

    /// Instances of every depth from one to seven, in buffers that still hold what an
    /// earlier instance left there. For the verifier the definition is applied to
    /// the reordered list, for every hidden index.
    #[test]
    fn one_workspace_serves_instances_of_every_depth() {
        let mut depths = Vec::new();
        for tau in [100, 50, 30, 20] {
            let params = VoleParams::new(SecurityLevel::L128, tau, 0, 100, 3, 3, 1)
                .expect("valid parameters");
            for bits in [1usize, 64, 173, 520] {
                let width = bits.div_ceil(8);
                let mut workspace = Workspace::new(params.d0(), bits).expect("small");
                workspace.strings.fill(0xa5);
                workspace.stack.fill(0x5a);
                for instance in [0, tau - 1, 0] {
                    let depth = params.depth(instance).expect("instance");
                    depths.push(depth);
                    let seeds = seeds(&params, instance);
                    let list = strings(&params, instance, &seeds, bits);
                    let (want_u, want_v) = by_definition(list.clone(), depth);
                    let mut u = vec![0xffu8; width];
                    let mut v = vec![0xffu8; depth * width];
                    convert_in(
                        &params,
                        instance,
                        &IV,
                        &seeds,
                        bits,
                        &mut u,
                        &mut v,
                        &mut workspace,
                    )
                    .expect("valid call");
                    assert_eq!(u, want_u, "depth {depth}");
                    assert_eq!(v, want_v.concat(), "depth {depth}");
                    for hidden in 0..list.len() {
                        let mut reordered: Vec<Vec<u8>> =
                            (0..list.len()).map(|j| list[j ^ hidden].clone()).collect();
                        reordered[0].fill(0);
                        let (_, want_q) = by_definition(reordered, depth);
                        let mut q = vec![0xffu8; depth * width];
                        convert_hidden_in(
                            &params,
                            instance,
                            &IV,
                            &seeds,
                            u16::try_from(hidden).expect("small"),
                            bits,
                            &mut q,
                            &mut workspace,
                        )
                        .expect("valid call");
                        assert_eq!(q, want_q.concat(), "depth {depth}, hidden {hidden}");
                    }
                }
            }
        }
        depths.sort_unstable();
        depths.dedup();
        assert_eq!(depths, [1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn the_hidden_fold_is_the_prover_fold_shifted_by_the_index() {
        let params = *FAEST_128F.vole();
        let bits = 200;
        let width = bits / 8;
        for instance in [0, 5] {
            let depth = params.depth(instance).expect("instance");
            let leaves = params.leaves_of(instance).expect("instance");
            let seeds = seeds(&params, instance);
            let mut u = vec![0u8; width];
            let mut v = vec![0u8; depth * width];
            convert_to_vole(&params, instance, &IV, &seeds, bits, &mut u, &mut v)
                .expect("valid call");
            for hidden in [0, 1, leaves / 2 + 3, leaves - 1] {
                // The verifier's view: the hidden slot is unknown.
                let mut revealed = seeds.clone();
                let lb = params.lambda().bytes();
                revealed[hidden * lb..(hidden + 1) * lb].fill(0);
                let mut q = vec![0xffu8; depth * width];
                let index = u16::try_from(hidden).expect("index fits");
                convert_to_vole_hidden(&params, instance, &IV, &revealed, index, bits, &mut q)
                    .expect("valid call");
                for (level, (q_column, v_column)) in
                    q.chunks(width).zip(v.chunks(width)).enumerate()
                {
                    let mut want = v_column.to_vec();
                    if (hidden >> level) & 1 == 1 {
                        xor_into(&mut want, &u);
                    }
                    assert_eq!(q_column, want.as_slice(), "hidden {hidden} level {level}");
                }
            }
        }
    }

    #[test]
    fn malformed_calls_are_typed_errors() {
        let params = *FAEST_128F.vole();
        assert_eq!(params.lambda(), SecurityLevel::L128);
        let seeds = seeds(&params, 1);
        let depth = params.depth(1).expect("instance");
        let (mut u, mut v) = (vec![0u8; 4], vec![0u8; depth * 4]);
        assert_eq!(
            convert_to_vole(&params, 17, &IV, &seeds, 32, &mut u, &mut v),
            Err(VoleError::InstanceOutOfRange {
                instance: 17,
                tau: 17
            })
        );
        assert_eq!(
            convert_to_vole(&params, 1, &IV, &seeds[1..], 32, &mut u, &mut v),
            Err(VoleError::InvalidLength {
                input: Input::Seeds,
                expected: seeds.len(),
                actual: seeds.len() - 1
            })
        );
        assert_eq!(
            convert_to_vole(&params, 1, &IV, &seeds, 33, &mut u, &mut v),
            Err(VoleError::InvalidLength {
                input: Input::Columns,
                expected: depth * 5,
                actual: depth * 4
            })
        );
        assert_eq!(
            convert_to_vole(&params, 1, &IV, &seeds, 32, &mut u[..3], &mut v),
            Err(VoleError::InvalidLength {
                input: Input::SmallVoleU,
                expected: 4,
                actual: 3
            })
        );
        assert_eq!(
            convert_to_vole_hidden(&params, 1, &IV, &seeds, 128, 32, &mut v),
            Err(VoleError::Bavc(BavcError::IndexOutOfRange {
                vector: 1,
                index: 128,
                leaves: 128
            }))
        );
        assert_eq!(
            convert_to_vole_hidden(&params, 1, &IV, &seeds, 0, 32, &mut v[1..]),
            Err(VoleError::InvalidLength {
                input: Input::Columns,
                expected: depth * 4,
                actual: depth * 4 - 1
            })
        );
        // Zero bits is a valid, empty conversion.
        assert_eq!(
            convert_to_vole(&params, 1, &IV, &seeds, 0, &mut [], &mut []),
            Ok(())
        );
    }
}
