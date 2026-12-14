//! Three independent Keccak-f[1600] states for matrix expansion and verification.
//!
//! Two states occupy the Arm SHA3 vector lanes. The third uses integer
//! rotates and Boolean instructions. Interleaving them lets the integer
//! and vector execution units work on different sponges in the same round.

use super::super::{HashBlocks, MIN_SQUEEZES, N, RATE_WORDS, read_rate};
use super::{Lanes, State1600, VECTOR_ROUNDS};
use core::arch::aarch64::*;

// Round r reads scalar words [5, 9, 1, 21] from spills[2*r..2*r+4],
// then writes their successors two slots further along. The overlapping
// windows require all input loads before either store. The last output
// fills slots 48..52. All pair accesses start on a 16-byte boundary.
#[repr(C, align(512))]
struct Frame {
    pair: Lanes,
    third: State1600,
    padding: [u64; 5],
    constants: [u64; 48],
    spills: [u64; 52],
}

const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    assert!(align_of::<Frame>() == 512);
    assert!(offset_of!(Frame, pair) == 0 && size_of::<Lanes>() == 400);
    assert!(offset_of!(Frame, third) == 400);
    assert!(offset_of!(Frame, constants) == 640);
    assert!(offset_of!(Frame, spills) == 1024);
    assert!(1024 + size_of::<[u64; 52]>() == 1440);
    assert!(size_of::<Frame>() == 1536);
};

/// Adjacent frame words load as a two-vector table. To pick byte j of a
/// zipped pair directly, skip the other stream's eight bytes when j ≥ 8,
/// then add eight for the high stream. The zero-fill index stays ≥ 32.
#[inline]
#[target_feature(enable = "sha3")]
pub(super) fn read_frame_lanes<const HIGH: bool, const COUNT: usize>(
    lanes: &Lanes,
    out: &mut [i32; COUNT],
) -> usize {
    super::super::decode_prefix::<COUNT, true>(out, |i, shuffle| {
        let j = 3 * i / 2;
        let table = uint8x16x2_t(
            vreinterpretq_u8_u64(lanes[j]),
            vreinterpretq_u8_u64(lanes[j + 1]),
        );
        let offset = vandq_u8(shuffle, vdupq_n_u8(8));
        let indices = vaddq_u8(vaddq_u8(shuffle, offset), vdupq_n_u8(8 * HIGH as u8));
        vqtbl2q_u8(table, indices)
    })
}

/// A short destination or multiple rejections in the fifth rate can
/// leave fewer than 32 coefficients to fill. Read only the remaining
/// three-word groups from this stream, keeping the common prefix path
/// free of a temporary copy of the entire Keccak state.
#[cold]
#[inline(never)]
#[target_feature(enable = "sha3")]
fn read_vector_tail<const HIGH: bool>(lanes: &Lanes, skip: usize, out: &mut [i32]) -> usize {
    let word = |v| {
        if HIGH {
            vgetq_lane_u64::<1>(v)
        } else {
            vgetq_lane_u64::<0>(v)
        }
    };
    let groups = lanes[..RATE_WORDS].as_chunks::<3>().0;
    super::super::read_uniform_coefficients(groups[skip..].iter().map(|group| group.map(word)), out)
}

#[inline]
#[target_feature(enable = "sha3")]
fn read_vector<const HIGH: bool>(lanes: &Lanes, out: &mut [i32]) -> usize {
    if let Some(prefix) = out.first_chunk_mut::<56>() {
        return read_frame_lanes::<HIGH, _>(lanes, prefix);
    }
    read_short::<HIGH>(lanes, out)
}

#[inline(never)]
#[target_feature(enable = "sha3")]
fn read_short<const HIGH: bool>(lanes: &Lanes, out: &mut [i32]) -> usize {
    let word = |i: usize| {
        if HIGH {
            vgetq_lane_u64::<1>(lanes[i])
        } else {
            vgetq_lane_u64::<0>(lanes[i])
        }
    };
    if let Some(prefix) = out.first_chunk_mut::<32>() {
        let count = read_frame_lanes::<HIGH, _>(lanes, prefix);
        if count == out.len() {
            return count;
        }
        let next = (word(12) & 0x7f_ffff) as i32;
        if count + 1 == out.len() && next < super::super::super::Q {
            out[count] = next;
            return count + 1;
        }
        return count + read_vector_tail::<HIGH>(lanes, 4, &mut out[count..]);
    }
    read_vector_tail::<HIGH>(lanes, 0, out)
}

impl Frame {
    #[inline]
    #[target_feature(enable = "sha3")]
    fn new(third: &State1600) -> Self {
        Self {
            pair: [vdupq_n_u64(0); 25],
            third: *third,
            padding: [0; 5],
            constants: VECTOR_ROUNDS,
            spills: [0; 52],
        }
    }

    #[inline]
    #[target_feature(enable = "sha3")]
    fn start_pair(&mut self, prefix: &State1600, [a, b]: [u64; 2]) {
        // matrix_prefix contains only rho, the SHAKE suffix in word
        // four and the high bit of the final rate word. Broadcast just
        // those words and clear all other rate and capacity bits.
        for (dst, word) in self.pair[..4].iter_mut().zip(prefix) {
            *dst = vdupq_n_u64(*word);
        }
        self.pair[5..].fill(vdupq_n_u64(0));
        self.pair[RATE_WORDS - 1] = vdupq_n_u64(prefix[RATE_WORDS - 1]);
        self.pair[4] = vcombine_u64(vcreate_u64(prefix[4] | a), vcreate_u64(prefix[4] | b));
    }

    /// Squeeze two matrix streams while the third lane absorbs the
    /// transcript. Only the final padded block of tr or mu signals reset.
    #[inline]
    #[target_feature(enable = "sha3")]
    fn absorb_pair<const COUNT: usize>(
        &mut self,
        left: &mut [i32; N],
        right: &mut [i32; N],
        mut filled: [usize; 2],
        mut absorb_next: impl FnMut(&mut State1600) -> bool,
    ) -> [usize; 2] {
        const { assert!(COUNT <= MIN_SQUEEZES) };
        for _ in 0..COUNT {
            let restart = absorb_next(&mut self.third);
            permute(self);
            if restart {
                self.third[8..].fill(0);
            }
            filled[0] += read_vector::<false>(&self.pair, &mut left[filled[0]..]);
            filled[1] += read_vector::<true>(&self.pair, &mut right[filled[1]..]);
        }
        filled
    }

    /// Refill just the matrix streams without advancing the transcript.
    #[inline]
    #[target_feature(enable = "sha3")]
    fn finish_pair(&self, out: [&mut [i32; N]; 2], filled: [usize; 2]) {
        if filled != [N; 2] {
            let mut states = [[0; 25]; 2];
            super::store(&mut states, self.pair);
            super::super::finish_pair(&mut states, out, filled);
        }
    }

    #[inline]
    #[target_feature(enable = "sha3")]
    fn squeeze(&mut self, [left, right, third]: [&mut [i32; N]; 3], filled: &mut [usize; 3]) {
        permute(self);
        filled[0] += read_vector::<false>(&self.pair, &mut left[filled[0]..]);
        filled[1] += read_vector::<true>(&self.pair, &mut right[filled[1]..]);
        filled[2] += read_rate(&self.third, &mut third[filled[2]..]);
    }

    #[inline]
    #[target_feature(enable = "sha3")]
    fn finish(&mut self, [left, right, third]: [&mut [i32; N]; 3], mut filled: [usize; 3]) {
        while filled != [N; 3] {
            self.squeeze([left, right, third], &mut filled);
        }
    }
}

/// Run whole matrix pairs alongside exactly five transcript blocks each.
/// A refill after the fifth rate must leave the transcript untouched.
#[inline]
#[target_feature(enable = "sha3")]
pub(in super::super) fn sample_with_message(
    prefix: &State1600,
    hash: &mut State1600,
    mu: &mut HashBlocks<'_>,
    nonces: &[[u64; 2]],
    out: &mut [[i32; N]],
) {
    assert_eq!(mu.len(), nonces.len() * MIN_SQUEEZES);
    assert_eq!(out.len(), 2 * nonces.len());
    let mut frame = Frame::new(hash);
    for (&pair, [left, right]) in nonces.iter().zip(out.as_chunks_mut::<2>().0) {
        frame.start_pair(prefix, pair);
        let filled =
            frame.absorb_pair::<MIN_SQUEEZES>(left, right, [0; 2], |state| mu.absorb_next(state));
        frame.finish_pair([left, right], filled);
    }
    *hash = frame.third;
}

/// Interleave the three remaining matrix entries A, B, C with the ready
/// prefix of the commitment H. In ML-DSA-44 run CH twice, ABH twice,
/// then ABC three times. For ML-DSA-65 run CH three times, ABH twice,
/// ABC twice and AB once. Thus every matrix stream gets five squeezes
/// and H consumes exactly four or five complete blocks.
#[target_feature(enable = "sha3")]
pub(in super::super) fn last_three(
    prefix: &State1600,
    hash: &mut State1600,
    row: usize,
    ready: &[super::Block],
    [a, b, c]: &mut [[i32; N]; 3],
) {
    debug_assert!(matches!((row, ready.len()), (3, 4) | (5, 5)));
    let nonce = (row << 8) as u64;
    let mut ch = [*hash, *prefix];
    ch[1][4] |= nonce | 2;
    let mut nc = 0;
    let (early, late) = ready.split_last_chunk::<2>().expect("two final blocks");
    for block in early {
        super::super::absorb(&mut ch[0], block);
        super::super::permute(&mut ch);
        nc += read_rate(&ch[1], &mut c[nc..]);
    }
    let mut frame = Frame::new(&ch[0]);
    frame.start_pair(prefix, [nonce, nonce | 1]);
    let mut blocks = late.iter();
    let [na, nb] = frame.absorb_pair::<2>(a, b, [0; 2], |state| {
        super::super::absorb(state, blocks.next().expect("two blocks"));
        false
    });
    *hash = frame.third;
    frame.third = ch[1];
    if early.len() == 2 {
        frame.finish([a, b, c], [na, nb, nc]);
    } else {
        // C is one squeeze ahead. Stop interleaving it after its fifth
        // rate and finish A and B together. Rejections can extend any lane.
        let mut filled = [na, nb, nc];
        for _ in 0..2 {
            frame.squeeze([a, b, c], &mut filled);
        }
        frame.finish_pair([a, b], [filled[0], filled[1]]);
        while filled[2] < N {
            super::super::permute(core::array::from_mut(&mut frame.third));
            filled[2] += read_rate(&frame.third, &mut c[filled[2]..]);
        }
    }
}

/// The first key block, challenge and row 7 column 5 all depend only
/// on the input. Keep the entire last state, including its capacity.
#[target_feature(enable = "sha3")]
pub(in super::super) fn open_87(prefix: &State1600, states: &mut [State1600; 2]) -> State1600 {
    let mut frame = Frame::new(prefix);
    frame.third[4] |= 0x705;
    frame.pair = super::load(states);
    permute(&mut frame);
    super::store(states, frame.pair);
    frame.third
}

/// Row 7 column 6 came from the preceding group. Of its remaining
/// entries A..F, F already has one rate. Advance EF twice, AB three
/// times and CD twice alongside the seven ready commitment blocks.
/// This leaves exactly two rates of ABF and three of CDE. Refills
/// advance only the matrix streams, never the commitment.
#[target_feature(enable = "sha3")]
pub(in super::super) fn sample_with_commitment(
    prefix: &State1600,
    hash: &mut State1600,
    ready: &[super::Block; 7],
    out: &mut [[i32; N]; 6],
    first_f: &State1600,
) {
    let mut frame = Frame::new(hash);
    let [a, b, c, d, e, f] = out;
    let mut blocks = ready.iter();
    let mut next = |state: &mut State1600| {
        super::super::absorb(state, blocks.next().expect("seven ready commitment blocks"));
        false
    };
    let mut initial = [*prefix, *first_f];
    initial[0][4] |= 0x704;
    frame.pair = super::load(&initial);
    let nf = read_rate(first_f, f);
    let [ne, nf] = frame.absorb_pair::<2>(e, f, [0, nf], &mut next);
    let mut tails = [[0; 25]; 2];
    super::store(&mut tails, frame.pair);

    frame.start_pair(prefix, [0x700, 0x701]);
    let [na, nb] = frame.absorb_pair::<3>(a, b, [0; 2], &mut next);
    let state = frame.third;
    frame.third = tails[1];
    frame.finish([a, b, f], [na, nb, nf]);
    frame.third = state;

    frame.start_pair(prefix, [0x702, 0x703]);
    let [nc, nd] = frame.absorb_pair::<2>(c, d, [0; 2], &mut next);
    *hash = frame.third;
    frame.third = tails[0];
    frame.finish([c, d, e], [nc, nd, ne]);
}

/// Consume one or two triples, advancing each stream independently
/// through its 256th accepted coefficient, including any extra squeezes.
#[target_feature(enable = "sha3")]
pub(in super::super) fn sample(prefix: &State1600, nonces: &[u64], out: &mut [[i32; N]]) {
    assert!(matches!(nonces.len(), 3 | 6));
    assert_eq!(nonces.len(), out.len());
    let mut frame = Frame::new(prefix);
    for (&[a, b, c], [left, right, third]) in nonces
        .as_chunks::<3>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<3>().0)
    {
        frame.start_pair(prefix, [a, b]);
        frame.third[..5].copy_from_slice(&prefix[..5]);
        frame.third[5..].fill(0);
        frame.third[RATE_WORDS - 1] = prefix[RATE_WORDS - 1];
        frame.third[4] |= c;
        frame.finish([left, right, third], [0; 3]);
    }
}

#[inline(never)]
#[target_feature(enable = "sha3")]
fn permute(x: &mut Frame) {
    #[cfg(test)]
    super::super::tests::record_triple();
    // SAFETY: field offsets, sizes and alignment are checked at compile time.
    // The final spill ends at byte 1440. All addresses and the number of
    // rounds depend only on the aligned pointer and immediate constants.
    #[allow(unsafe_code)]
    unsafe {
        // The clobbers exclude the platform register x18, LLVM's x19,
        // frame pointer x29 and SP. The kernel makes no calls.
        core::arch::asm!(r#"

        // At each round boundary v0..v24 hold two interleaved states.
        // The third state uses x0..17 and x20..22 in order, skipping spilled
        // indices 1, 5, 9 and 21. Keep words 1, 5 and 21 in x24, x23 and x28
        // for the next theta. Only word 9 needs a reload for parity.
        ldp q0,q1,[x28,#0]
        ldp q2,q3,[x28,#32]
        ldp q4,q5,[x28,#64]
        ldp q6,q7,[x28,#96]
        ldp q8,q9,[x28,#128]
        ldp q10,q11,[x28,#160]
        ldp q12,q13,[x28,#192]
        ldp q14,q15,[x28,#224]
        ldp q16,q17,[x28,#256]
        ldp q18,q19,[x28,#288]
        ldp q20,q21,[x28,#320]
        ldp q22,q23,[x28,#352]
        ldr q24,[x28,#384]
        ldr x0,[x28,#400]
        ldr x24,[x28,#408]
        ldr x1,[x28,#416]
        ldr x2,[x28,#424]
        ldr x3,[x28,#432]
        ldr x23,[x28,#440]
        ldr x4,[x28,#448]
        ldr x5,[x28,#456]
        ldr x6,[x28,#464]
        ldr x27,[x28,#472]
        add x26,x28,#1024
        stp x23,x27,[x26]
        ldr x7,[x28,#480]
        ldr x8,[x28,#488]
        ldr x9,[x28,#496]
        ldr x10,[x28,#504]
        ldr x11,[x28,#512]
        ldr x12,[x28,#520]
        ldr x13,[x28,#528]
        ldr x14,[x28,#536]
        ldr x15,[x28,#544]
        ldr x16,[x28,#552]
        ldr x17,[x28,#560]
        ldr x20,[x28,#576]
        ldr x21,[x28,#584]
        ldr x22,[x28,#592]

        // The frame starts on a 512-byte boundary. The low nine bits of the
        // constant pointer start at 128 and reach zero after six groups of four rounds.
        add x27,x28,#640
        ldr x28,[x28,#568]
        stp x24,x28,[x26,#16]
        2:
        .irp ofs,0,16,32,48

        // Theta column parities C[0..5] in x23,24,25,26,28 and v25,27,28,29,26.
        eor x23,x23,x0
        eor x23,x23,x7
        eor x23,x23,x12
        eor x23,x23,x17
        eor x24,x24,x4
        eor3 v25.16b, v0.16b, v5.16b, v10.16b
        eor x24,x24,x8
        eor3 v27.16b, v1.16b, v6.16b, v11.16b
        eor x24,x24,x13
        eor x24,x24,x28
        eor3 v28.16b, v2.16b, v7.16b, v12.16b
        eor x25,x1,x5
        eor x25,x25,x9
        eor3 v29.16b, v3.16b, v8.16b, v13.16b
        eor x25,x25,x14
        eor x25,x25,x20
        eor3 v26.16b, v4.16b, v9.16b, v14.16b
        eor x26,x2,x6
        eor x26,x26,x10
        eor3 v25.16b, v25.16b, v15.16b, v20.16b
        eor x26,x26,x15
        eor x26,x26,x21
        eor3 v27.16b, v27.16b, v16.16b, v21.16b
        eor x28,x3,x11
        eor x28,x28,x16
        eor3 v28.16b, v28.16b, v17.16b, v22.16b
        eor x28,x28,x22
        ldr x30,[x27,#(392+\ofs)]
        eor3 v29.16b, v29.16b, v18.16b, v23.16b
        eor x28,x28,x30

        // D[x] = C[x-1] XOR ROL(C[x+1],1) with indices modulo 5.
        // D[0..5] in x30,23,24,25,26 and v30,31,27,28,29.
        eor x30,x28,x24,ror #63
        eor3 v26.16b, v26.16b, v19.16b, v24.16b
        eor x24,x24,x26,ror #63
        eor x26,x26,x23,ror #63
        rax1 v30.2d, v26.2d, v27.2d
        eor x23,x23,x25,ror #63
        eor x25,x25,x28,ror #63
        rax1 v31.2d, v25.2d, v28.2d

        // Fold theta into rho and pi. Rotate A[x+5y] XOR D[x] and place it
        // at j = y + 5*((2*x+3*y)%5). The orders below permit reusing a
        // register only after its last input or column correction is read.
        // Scalar input indices (all 25 chi inputs stay in registers)
        // 4 0 3 18 17 11 24 2 12 13 19 23 15 7 22 10 14 6 20 5 9 8 16 21 1
        // Vector input indices (use v(j+5) for columns 0 and 1, else v(j))
        // 2 6 8 12 16 7 13 10 19 3 23 15 18 1 17 11 9 22 14 20 4 24 21 5 0
        eor x28,x3,x26
        rax1 v27.2d, v27.2d, v29.2d
        ror x28,x28,#37
        eor x3,x0,x30
        rax1 v28.2d, v28.2d, v26.2d
        eor x0,x2,x25
        ror x0,x0,#36
        rax1 v29.2d, v29.2d, v25.2d
        eor x2,x15,x25
        ror x2,x2,#43
        xar v25.2d, v2.2d, v27.2d, #2
        eor x15,x14,x24
        ror x15,x15,#49
        xar v6.2d, v6.2d, v31.2d, #20
        eor x14,x8,x23
        ror x14,x14,#54
        xar v26.2d, v8.2d, v28.2d, #9
        eor x8,x22,x26
        ror x8,x8,#50
        xar v2.2d, v12.2d, v27.2d, #21
        eor x22,x1,x24
        ror x22,x22,#2
        xar v8.2d, v16.2d, v31.2d, #19
        eor x1,x9,x24
        ror x1,x1,#21
        xar v16.2d, v7.2d, v27.2d, #58
        eor x9,x10,x25
        ror x9,x9,#39
        xar v12.2d, v13.2d, v28.2d, #39
        eor x10,x16,x26
        ror x10,x10,#56
        xar v7.2d, v10.2d, v30.2d, #61
        eor x16,x21,x25
        xar v13.2d, v19.2d, v29.2d, #56
        ror x16,x16,#8
        eor x21,x12,x30
        xar v10.2d, v3.2d, v28.2d, #36
        ror x21,x21,#23
        eor x12,x5,x24
        xar v19.2d, v23.2d, v28.2d, #8
        ror x12,x12,#58
        eor x24,x20,x24
        xar v23.2d, v15.2d, v30.2d, #23
        ror x24,x24,#3
        eor x5,x7,x30
        xar v3.2d, v18.2d, v28.2d, #43
        ror x5,x5,#61
        eor x20,x11,x26
        xar v15.2d, v1.2d, v31.2d, #63
        ror x20,x20,#25
        eor x7,x4,x23
        xar v18.2d, v17.2d, v27.2d, #49
        ror x7,x7,#20
        eor x11,x17,x30
        xar v17.2d, v11.2d, v31.2d, #54
        ror x11,x11,#46
        ldp x17,x4,[x27,#(384+\ofs)]
        xar v11.2d, v9.2d, v29.2d, #44
        eor x17,x17,x30
        ror x17,x17,#28
        xar v9.2d, v22.2d, v27.2d, #3
        eor x4,x4,x26
        ror x4,x4,#44
        xar v22.2d, v14.2d, v29.2d, #25
        eor x30,x6,x25
        xar v14.2d, v20.2d, v30.2d, #46
        ror x30,x30,#9
        eor x6,x13,x23
        xar v20.2d, v4.2d, v29.2d, #37
        ror x6,x6,#19
        ldp x13,x26,[x27,#(400+\ofs)]
        xar v4.2d, v24.2d, v29.2d, #50
        eor x26,x26,x23
        ror x26,x26,#62
        xar v24.2d, v21.2d, v31.2d, #62
        eor x13,x13,x23
        ror x13,x13,#63
        xar v21.2d, v5.2d, v30.2d, #28

        // Chi computes B[x] XOR (B[x+2] AND NOT B[x+1]) within each row.
        // Scalar B register numbers by row, with x25 available for BIC
        // 3 7 1 2 8 | 0 4 5 6 24 | 13 12 9 10 11 | 28 17 14 15 16 | 22 30 20 21 26
        // Start at word 9 so words 9 and 5 can spill as a pair before x25
        // is reused. Then finish this row and process rows 0, 2, 3 and 4.
        bic x25,x4,x0
        eor x25,x24,x25
        eor v5.16b, v0.16b, v30.16b
        bic x23,x5,x4
        eor x23,x0,x23
        ldr q31,[x27,#\ofs]
        stp x23,x25,[x27,#(400+\ofs)]
        bic x25,x6,x5
        bcax v0.16b, v5.16b, v2.16b, v6.16b
        eor x4,x4,x25
        bic x25,x24,x6
        bcax v1.16b, v6.16b, v3.16b, v2.16b
        eor x5,x5,x25
        bic x25,x0,x24
        bcax v2.16b, v2.16b, v4.16b, v3.16b
        eor x6,x6,x25
        bic x25,x1,x7
        bcax v3.16b, v3.16b, v5.16b, v4.16b
        eor x0,x3,x25
        bcax v4.16b, v4.16b, v6.16b, v5.16b
        bic x25,x2,x1
        eor x24,x7,x25
        bcax v5.16b, v10.16b, v7.16b, v11.16b
        bic x25,x8,x2
        eor x1,x1,x25
        bcax v6.16b, v11.16b, v8.16b, v7.16b
        bic x25,x3,x8
        eor x2,x2,x25
        bcax v7.16b, v7.16b, v9.16b, v8.16b
        bic x25,x7,x3
        eor x3,x8,x25
        bcax v8.16b, v8.16b, v10.16b, v9.16b
        bic x25,x9,x12
        eor x7,x13,x25
        bcax v9.16b, v9.16b, v11.16b, v10.16b
        bic x25,x10,x9
        eor x8,x12,x25
        bcax v10.16b, v15.16b, v12.16b, v16.16b
        bic x25,x11,x10
        eor x9,x9,x25
        bcax v11.16b, v16.16b, v13.16b, v12.16b
        bic x25,x13,x11
        eor x10,x10,x25
        bcax v12.16b, v12.16b, v14.16b, v13.16b
        bic x25,x12,x13
        eor x11,x11,x25
        bcax v13.16b, v13.16b, v15.16b, v14.16b
        bic x25,x14,x17
        eor x12,x28,x25
        bcax v14.16b, v14.16b, v16.16b, v15.16b
        bic x25,x15,x14
        bcax v15.16b, v20.16b, v17.16b, v21.16b
        eor x13,x17,x25
        bic x25,x16,x15
        bcax v16.16b, v21.16b, v18.16b, v17.16b
        eor x14,x14,x25
        bic x25,x28,x16
        bcax v17.16b, v17.16b, v19.16b, v18.16b
        eor x15,x15,x25
        bic x25,x17,x28
        bcax v18.16b, v18.16b, v20.16b, v19.16b
        eor x16,x16,x25
        bic x25,x20,x30
        bcax v19.16b, v19.16b, v21.16b, v20.16b
        eor x17,x22,x25
        bic x25,x21,x20
        bcax v20.16b, v25.16b, v22.16b, v26.16b
        eor x28,x30,x25
        stp x24,x28,[x27,#(416+\ofs)]
        bcax v21.16b, v26.16b, v23.16b, v22.16b
        bic x25,x26,x21
        eor x20,x20,x25
        bcax v22.16b, v22.16b, v24.16b, v23.16b
        bic x25,x22,x26
        eor x21,x21,x25
        bcax v23.16b, v23.16b, v25.16b, v24.16b
        bic x25,x30,x22
        eor x22,x26,x25
        bcax v24.16b, v24.16b, v26.16b, v25.16b

        // Iota uses the low word of the duplicated constant in v31.
        ldr x30,[x27,#\ofs]
        eor x0,x0,x30
        eor v0.16b,v0.16b,v31.16b
        .endr
        add x27,x27,#64
        tst x27,#511
        b.ne 2b

        // x27 now points just past the constants. Recover the frame address
        // and reload word 9. The other three spill words are still in registers.
        sub x26,x27,#1024
        stp q0,q1,[x26,#0]
        stp q2,q3,[x26,#32]
        stp q4,q5,[x26,#64]
        stp q6,q7,[x26,#96]
        stp q8,q9,[x26,#128]
        stp q10,q11,[x26,#160]
        stp q12,q13,[x26,#192]
        stp q14,q15,[x26,#224]
        stp q16,q17,[x26,#256]
        stp q18,q19,[x26,#288]
        stp q20,q21,[x26,#320]
        stp q22,q23,[x26,#352]
        str q24,[x26,#384]
        stp x0,x24,[x26,#400]
        stp x1,x2,[x26,#416]
        stp x3,x23,[x26,#432]
        stp x4,x5,[x26,#448]
        str x6,[x26,#464]
        ldr x30,[x27,#392]
        str x30,[x26,#472]
        stp x7,x8,[x26,#480]
        stp x9,x10,[x26,#496]
        str x11,[x26,#512]
        str x12,[x26,#520]
        str x13,[x26,#528]
        str x14,[x26,#536]
        str x15,[x26,#544]
        str x16,[x26,#552]
        str x17,[x26,#560]
        str x28,[x26,#568]
        str x20,[x26,#576]
        str x21,[x26,#584]
        str x22,[x26,#592]
        "#,
          inout("x28") core::ptr::from_mut(x) => _,
          out("v0") _, out("v1") _, out("v2") _, out("v3") _,
          out("v4") _, out("v5") _, out("v6") _, out("v7") _,
          out("v8") _, out("v9") _, out("v10") _, out("v11") _,
          out("v12") _, out("v13") _, out("v14") _, out("v15") _,
          out("v16") _, out("v17") _, out("v18") _, out("v19") _,
          out("v20") _, out("v21") _, out("v22") _, out("v23") _,
          out("v24") _, out("v25") _, out("v26") _, out("v27") _,
          out("v28") _, out("v29") _, out("v30") _, out("v31") _,
          out("x0") _, out("x1") _, out("x2") _, out("x3") _,
          out("x4") _, out("x5") _, out("x6") _, out("x7") _,
          out("x8") _, out("x9") _, out("x10") _, out("x11") _,
          out("x12") _, out("x13") _, out("x14") _, out("x15") _,
          out("x16") _, out("x17") _, out("x20") _, out("x21") _,
          out("x22") _, out("x23") _, out("x24") _, out("x25") _,
          out("x26") _, out("x27") _, out("x30") _,
          options(nostack)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::read_tail;
    use super::*;

    #[test]
    fn four_round_groups_stop_after_the_last_constant() {
        let start = core::mem::offset_of!(Frame, constants);
        for group in 1..=6 {
            // The loop tests the low nine bits after each 64-byte advance.
            assert_eq!((start + 64 * group) & 511 == 0, group == 6);
        }
    }

    #[target_feature(enable = "sha3")]
    fn compare(mut expected: [State1600; 3]) {
        let mut frame = Frame {
            pair: super::super::load(&[expected[0], expected[1]]),
            third: expected[2],
            padding: [0; 5],
            constants: VECTOR_ROUNDS,
            // No spill may rely on the previous value of a scratch slot.
            spills: [u64::MAX; 52],
        };
        for _ in 0..2 {
            keccak::Keccak::new().with_f1600(|f| expected.iter_mut().for_each(f));
            permute(&mut frame);
            let mut pair = [[0; 25]; 2];
            super::super::store(&mut pair, frame.pair);
            assert_eq!(pair, [expected[0], expected[1]]);
            assert_eq!(frame.third, expected[2]);
            assert_eq!(frame.constants, VECTOR_ROUNDS);
            assert_eq!(frame.padding, [0; 5]);
        }
    }

    #[test]
    fn mixed_pair_refill_preserves_the_transcript_and_both_matrix_streams() {
        use super::super::super::super::matrix_entry;
        use super::super::super::{absorb, has_sha3, matrix_prefix};
        if !has_sha3() {
            return;
        }
        let rho = core::array::from_fn(|i| (7 * i + 3) as u8);
        let blocks: [super::super::Block; 4] =
            core::array::from_fn(|j| core::array::from_fn(|i| (j * 53 + i) as u8));
        let mut expected =
            core::array::from_fn(|i| (1 + i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut input = HashBlocks {
            full: &blocks,
            ..HashBlocks::default()
        };
        let mut left = [0; N];
        let mut right = [0; N];
        // SAFETY: the runtime check establishes SHA3 support.
        #[allow(unsafe_code)]
        let hash = unsafe {
            let mut frame = Frame::new(&expected);
            frame.start_pair(&matrix_prefix(&rho), [6, 0x106]);
            // Four squeezes expose at most 224 coefficients per stream,
            // so both must take the normally rare refill branch.
            let filled = frame.absorb_pair::<4>(&mut left, &mut right, [0; 2], |state| {
                input.absorb_next(state)
            });
            assert!(filled.into_iter().all(|n| n < N));
            frame.finish_pair([&mut left, &mut right], filled);
            frame.third
        };
        keccak::Keccak::new().with_f1600(|f| {
            for block in &blocks {
                absorb(&mut expected, block);
                f(&mut expected);
            }
        });
        assert_eq!(hash, expected);
        assert_eq!(left, matrix_entry(&rho, 0, 6).coeffs);
        assert_eq!(right, matrix_entry(&rho, 1, 6).coeffs);
    }

    #[test]
    fn opening_and_last_row_preserve_all_states_across_refills() {
        use super::super::super::super::matrix_entry;
        use super::super::super::{absorb, has_sha3, matrix_prefix};
        if !has_sha3() {
            return;
        }
        let rho = core::array::from_fn(|i| (13 * i + 9) as u8);
        let prefix = matrix_prefix(&rho);
        let mut first = prefix;
        first[4] |= 0x705;
        let mut states = [[13; 25], [29; 25]];
        let mut reference = states;
        keccak::Keccak::new().with_f1600(|f| {
            f(&mut first);
            reference.iter_mut().for_each(f);
        });
        // SAFETY: the feature check establishes SHA3 support.
        #[allow(unsafe_code)]
        let saved = unsafe { open_87(&prefix, &mut states) };
        assert_eq!(states, reference);
        assert_eq!(saved, first);
        let blocks = core::array::from_fn(|j| core::array::from_fn(|i| (j * 97 + i) as u8));
        // The synthetic first rate rejects every candidate, forcing at
        // least one extra squeeze of F after its two partners finish.
        for start in [saved, [u64::MAX; 25]] {
            let mut hash = [37; 25];
            let mut expected = hash;
            let mut last = [0; N];
            let mut state = start;
            let mut n = read_tail(&state, 0, &mut last);
            keccak::Keccak::new().with_f1600(|f| {
                for block in &blocks {
                    absorb(&mut expected, block);
                    f(&mut expected);
                }
                while n < N {
                    f(&mut state);
                    n += read_tail(&state, 0, &mut last[n..]);
                }
            });
            let mut out = [[-1; N]; 6];
            // SAFETY: the feature check above covers both runs.
            #[allow(unsafe_code)]
            unsafe {
                sample_with_commitment(&prefix, &mut hash, &blocks, &mut out, &start)
            };
            assert_eq!(hash, expected);
            assert_eq!(out[5], last);
            for (i, entry) in out
                .iter()
                .enumerate()
                .take(if start == saved { 6 } else { 5 })
            {
                assert_eq!(*entry, matrix_entry(&rho, 7, i).coeffs);
            }
        }
    }

    #[test]
    fn triple_matches_independent_permutations_including_capacity_and_spills() {
        if !super::super::super::has_sha3() {
            return;
        }
        let mut dense = 0xdcbe_5fa7_3fc1_9fa5_u64;
        let check = |states| {
            // SAFETY: the feature check covers every call.
            #[allow(unsafe_code)]
            unsafe {
                compare(states)
            }
        };
        check([[0; 25]; 3]);
        for bit in 0..1600 {
            let mut states = [[0; 25], [u64::MAX; 25], [0; 25]];
            states[0][bit / 64] ^= 1 << (bit % 64);
            states[1][24 - bit / 64] ^= 1 << (63 - bit % 64);
            states[2][(bit / 64 + 7) % 25] ^= 1 << ((bit + 33) % 64);
            check(states);
            check(core::array::from_fn(|_| {
                core::array::from_fn(|_| {
                    dense ^= dense << 13;
                    dense ^= dense >> 7;
                    dense ^= dense << 17;
                    dense
                })
            }));
        }
    }

    #[test]
    fn interleaved_sampler_preserves_partial_rates_and_independent_rejections() {
        if !super::super::super::has_sha3() {
            return;
        }
        for rejected in 0..=57 {
            let states = [0, 1].map(|lane| {
                let mut bytes = [0xff; 200];
                for (i, chunk) in bytes[..168].chunks_exact_mut(3).enumerate() {
                    let pos = if lane == 0 { i } else { 55 - i };
                    if pos != rejected && !(rejected == 57 && pos % 3 == lane) {
                        let value = (0x800000 | (19 * i + lane)) as u32;
                        chunk.copy_from_slice(&value.to_le_bytes()[..3]);
                    }
                }
                core::array::from_fn(|i| u64::from_le_bytes(bytes.as_chunks::<8>().0[i]))
            });
            for len in 0..=57 {
                for (lane, state) in states.iter().enumerate() {
                    let mut expected = [-1; 57];
                    let mut actual = [-1; 57];
                    let n = read_tail(state, 0, &mut expected[..len]);
                    // SAFETY: the feature check covers load and both lane reads.
                    #[allow(unsafe_code)]
                    let count = unsafe {
                        let pair = super::super::load(&states);
                        if lane == 0 {
                            read_vector::<false>(&pair, &mut actual[..len])
                        } else {
                            read_vector::<true>(&pair, &mut actual[..len])
                        }
                    };
                    assert_eq!(count, n);
                    assert_eq!(actual[..n], expected[..n]);
                    assert_eq!(actual[len..], expected[len..]);
                }
            }
        }
    }
}
