//! Five independent Keccak-f[1600] states on Apple silicon.
//!
//! Run two vector rounds per scalar round. After 12 scalar rounds the
//! first vector pair is complete. Exchange it for the second pair and
//! finish both that pair and the scalar state in the remaining 12 rounds.
//! No rate bytes are read until all five permutations have finished.
use super::super::{HashBlocks, MIN_SQUEEZES, N, RATE_WORDS, read_rate};
use super::{Block, KEY_RATE, Lanes, State1600, VECTOR_ROUNDS, triple::read_vector};
use core::arch::aarch64::*;

#[repr(C, align(2048))]
struct Five {
    first: Lanes,
    scalar: State1600,
    gap: u64,
    second: Lanes,
    pad: [u64; 34],
    groups: [[u64; 32]; 6],
    final_spills: [u64; 4],
}
const _: () = {
    use core::mem::{align_of, offset_of, size_of};
    assert!(size_of::<Five>() == 4096 && align_of::<Five>() == 2048);
    assert!(offset_of!(Five, first) == 0 && size_of::<Lanes>() == 400);
    assert!(size_of::<State1600>() == 200);
    assert!(offset_of!(Five, scalar) == 400);
    assert!(offset_of!(Five, second) == 608);
    assert!(offset_of!(Five, groups) == 1280);
    assert!(offset_of!(Five, final_spills) == 2816);
};
// Each 256-byte group holds four scalar and eight vector rounds.
// Bytes 0..80 hold the sliding spill windows for scalar words 5, 9, 1
// and 21. A window starts every 16 bytes. The last round writes into
// the following group (or final_spills). Bytes 96..224 are duplicated
// vector constants. Bytes 224..256 hold the four scalar constants.
const GROUPS: [[u64; 32]; 6] = {
    let mut groups = [[0; 32]; 6];
    let mut i = 0;
    while i < 24 {
        groups[i / 4][28 + i % 4] = VECTOR_ROUNDS[2 * i];
        let mut j = 0;
        while j < 4 {
            groups[i / 4][12 + 4 * (i % 4) + j] = VECTOR_ROUNDS[(i * 4 + j) % 48];
            j += 1;
        }
        i += 1;
    }
    groups
};
/// SHAKE128(rho || column || row). The prefix already contains both padding bits.
#[inline]
fn start(prefix: &State1600, nonce: u64) -> State1600 {
    let mut state = *prefix;
    state[4] |= nonce;
    state
}

impl Five {
    #[target_feature(enable = "sha3")]
    fn new() -> Self {
        let empty = [vdupq_n_u64(0); 25];
        Self {
            first: empty,
            scalar: [0; 25],
            second: empty,
            gap: 0,
            pad: [0; 34],
            groups: GROUPS,
            final_spills: [0; 4],
        }
    }

    #[inline]
    #[target_feature(enable = "sha3")]
    fn begin(&mut self, prefix: &State1600, nonces: [u64; 4]) {
        let pair = |a, b| {
            let mut v = [vdupq_n_u64(0); 25];
            for (dst, word) in v[..4].iter_mut().zip(prefix) {
                *dst = vdupq_n_u64(*word);
            }
            v[4] = vcombine_u64(vcreate_u64(prefix[4] | a), vcreate_u64(prefix[4] | b));
            v[RATE_WORDS - 1] = vdupq_n_u64(prefix[RATE_WORDS - 1]);
            v
        };
        self.first = pair(nonces[0], nonces[1]);
        self.second = pair(nonces[2], nonces[3]);
    }

    #[inline]
    #[target_feature(enable = "sha3")]
    fn read_four(&self, out: &mut [[i32; N]; 4], filled: &mut [usize; 4]) {
        for (i, lanes) in [(0, &self.first), (2, &self.second)] {
            filled[i] += read_vector::<false>(lanes, &mut out[i][filled[i]..]);
            filled[i + 1] += read_vector::<true>(lanes, &mut out[i + 1][filled[i + 1]..]);
        }
    }

    /// Extra matrix squeezes never advance a key, message or commitment sponge.
    #[target_feature(enable = "sha3")]
    fn with_message(
        &mut self,
        prefix: &State1600,
        mu: &mut HashBlocks<'_>,
        nonces: [u64; 4],
        out: &mut [[i32; N]; 4],
    ) {
        self.begin(prefix, nonces);
        let mut fill = [0; 4];
        for _ in 0..MIN_SQUEEZES {
            let restart = mu.absorb_next(&mut self.scalar);
            permute5(self);
            if restart {
                self.scalar[8..].fill(0);
            }
            self.read_four(out, &mut fill);
        }
        if fill != [N; 4] {
            for (i, lanes) in [self.first, self.second].into_iter().enumerate() {
                let mut pair = [[0; 25]; 2];
                super::store(&mut pair, lanes);
                super::super::finish_pair(
                    &mut pair,
                    out.as_chunks_mut::<2>().0[i].each_mut(),
                    [fill[2 * i], fill[2 * i + 1]],
                );
            }
        }
    }

    #[target_feature(enable = "sha3")]
    fn sample(&mut self, prefix: &State1600, [a, b, c, d, e]: [u64; 5], out: &mut [[i32; N]; 5]) {
        self.begin(prefix, [a, b, c, d]);
        self.scalar = start(prefix, e);
        let (four, last) = out.split_first_chunk_mut::<4>().unwrap();
        let mut fill = [0; 4];
        let mut n = 0;
        while fill != [N; 4] || n != N {
            permute5(self);
            self.read_four(four, &mut fill);
            n += read_rate(&self.scalar, &mut last[0][n..]);
        }
    }
}

#[target_feature(enable = "sha3")]
pub(in super::super) fn open(prefix: &State1600, states: &mut [State1600; 2]) -> [State1600; 3] {
    let mut frame = Five::new();
    frame.first = super::load(states);
    frame.second = super::load(&[start(prefix, 0x604), start(prefix, 0x605)]);
    frame.scalar = start(prefix, 0x606);
    permute5(&mut frame);
    super::store(states, frame.first);
    let mut saved = [[0; 25]; 3];
    super::store(saved.first_chunk_mut::<2>().unwrap(), frame.second);
    saved[2] = frame.scalar;
    saved
}

#[cold]
#[inline(never)]
fn refill(state: &mut State1600, mut out: &mut [i32]) {
    while !out.is_empty() {
        super::super::permute(core::array::from_mut(state));
        let n = read_rate(state, out);
        out = &mut out[n..];
    }
}

impl Five {
    /// Finish row six's last three entries and begin D and E of row seven.
    #[target_feature(enable = "sha3")]
    fn bridge(
        &mut self,
        prefix: &State1600,
        saved: &[State1600; 3],
        tail: &mut [[i32; N]; 3],
        last: &mut [[i32; N]; 2],
    ) -> [usize; 7] {
        let mut used = core::array::from_fn::<_, 3, _>(|i| read_rate(&saved[i], &mut tail[i]));
        let mut fill = [0; 7];
        self.first = super::load(saved.first_chunk::<2>().unwrap());
        self.scalar = saved[2];
        self.second = super::load(&[start(prefix, 0x703), start(prefix, 0x704)]);
        for _ in 1..MIN_SQUEEZES {
            permute5(self);
            used[0] += read_vector::<false>(&self.first, &mut tail[0][used[0]..]);
            used[1] += read_vector::<true>(&self.first, &mut tail[1][used[1]..]);
            used[2] += read_rate(&self.scalar, &mut tail[2][used[2]..]);
            fill[3] += read_vector::<false>(&self.second, &mut last[0][fill[3]..]);
            fill[4] += read_vector::<true>(&self.second, &mut last[1][fill[4]..]);
        }
        if used != [N; 3] {
            let mut pair = [[0; 25]; 2];
            super::store(&mut pair, self.first);
            for i in 0..2 {
                refill(&mut pair[i], &mut tail[i][used[i]..]);
            }
            refill(&mut self.scalar, &mut tail[2][used[2]..]);
        }
        fill
    }

    /// The matrix columns A..G need 5, 5, 5, 1, 1, 5 and 5 more rates.
    /// The scalar sponge takes one commitment block per call. The last
    /// call duplicates G. Ignore the spare lane so even a rare refill
    /// continues with the correct state and coefficient cursor.
    #[target_feature(enable = "sha3")]
    fn finish(
        &mut self,
        prefix: &State1600,
        hash: &mut State1600,
        blocks: &[Block; 7],
        out: &mut [[i32; N]; 7],
        mut filled: [usize; 7],
    ) {
        let mut states = core::array::from_fn::<_, 7, _>(|i| start(prefix, 0x700 + i as u64));
        super::store(states[3..].first_chunk_mut::<2>().unwrap(), self.second);
        self.scalar = *hash;
        let mut next = blocks.iter();
        for ([a, b, c, d], count) in [
            ([3, 4, 0, 1], 1),
            ([2, 5, 0, 1], 1),
            ([2, 5, 0, 6], 2),
            ([2, 5, 1, 6], 2),
            ([0, 1, 6, 6], 1),
        ] {
            self.first = super::load(&[states[a], states[b]]);
            self.second = super::load(&[states[c], states[d]]);
            for _ in 0..count {
                super::super::absorb(&mut self.scalar, next.next().unwrap());
                permute5(self);
                filled[a] += read_vector::<false>(&self.first, &mut out[a][filled[a]..]);
                filled[b] += read_vector::<true>(&self.first, &mut out[b][filled[b]..]);
                if c != d {
                    filled[c] += read_vector::<false>(&self.second, &mut out[c][filled[c]..]);
                }
                filled[d] += read_vector::<true>(&self.second, &mut out[d][filled[d]..]);
            }
            for (x, y, pair) in [(a, b, self.first), (c, d, self.second)] {
                let mut v = [[0; 25]; 2];
                super::store(&mut v, pair);
                states[x] = v[0];
                states[y] = v[1];
            }
        }
        #[cfg(test)]
        super::super::tests::record_spare();
        *hash = self.scalar;
        if filled != [N; 7] {
            for i in 0..7 {
                refill(&mut states[i], &mut out[i][filled[i]..]);
            }
        }
    }
}

/// Short inputs use one padded message block. The caller can take a
/// complete suffix of packed rows before row four or row six.
#[target_feature(enable = "sha3")]
pub(in super::super) fn rows<const L: usize>(
    prefix: &State1600,
    hash: &mut State1600,
    mu: &mut HashBlocks<'_>,
    saved: &[State1600; 3],
    t: &mut [[i32; N]; 11],
    transcript: &mut [u8],
    mut suffix: impl FnMut(&mut [u8]) -> bool,
    mut pack: impl FnMut(usize, &[[i32; N]; L], &mut [u8]),
) -> usize {
    const ROW: usize = N / 2;
    debug_assert_eq!(L, 7);
    debug_assert_eq!(mu.len(), 20);
    let mut f = Five::new();
    f.scalar = *hash;

    let mut row = |i: usize, entries: &[[i32; N]], bytes: &mut [u8]| {
        let at = 64 + i * ROW;
        pack(i, entries.first_chunk().unwrap(), &mut bytes[at..at + ROW]);
    };
    // Entries 0..16 advance alongside 19 remaining key blocks and mu.
    // Row 0 lives in slots 1..8. Slot 8 already holds row 2 column 6
    // when row 1 overwrites slots 0..7.
    f.with_message(prefix, mu, [0, 1, 2, 3], t[1..].first_chunk_mut().unwrap());
    f.with_message(
        prefix,
        mu,
        [4, 5, 6, 0x206],
        t[5..].first_chunk_mut().unwrap(),
    );
    row(0, &t[1..], transcript);
    f.with_message(
        prefix,
        mu,
        [0x100, 0x101, 0x102, 0x103],
        t.first_chunk_mut().unwrap(),
    );
    f.with_message(
        prefix,
        mu,
        [0x104, 0x105, 0x106, 0x205],
        t[4..].first_chunk_mut().unwrap(),
    );
    row(1, t, transcript);
    *hash = f.scalar;
    // Pack at offsets 2, 1, 3 and 4. The group crossing rows 3..5
    // leaves the last column of row 5 in slot 10 until packing.
    f.sample(
        prefix,
        [0x200, 0x201, 0x202, 0x203, 0x204],
        t[2..].first_chunk_mut().unwrap(),
    );
    row(2, &t[2..], transcript);
    f.sample(
        prefix,
        [0x300, 0x301, 0x302, 0x303, 0x304],
        t[1..].first_chunk_mut().unwrap(),
    );
    f.sample(
        prefix,
        [0x305, 0x306, 0x405, 0x406, 0x506],
        t[6..].first_chunk_mut().unwrap(),
    );
    row(3, &t[1..], transcript);
    if suffix(&mut transcript[64 + 4 * ROW..64 + 8 * ROW]) {
        return 0;
    }
    f.sample(
        prefix,
        [0x400, 0x401, 0x402, 0x403, 0x404],
        t[3..].first_chunk_mut().unwrap(),
    );
    row(4, &t[3..], transcript);
    f.sample(
        prefix,
        [0x600, 0x601, 0x602, 0x603, 0x500],
        t.first_chunk_mut().unwrap(),
    );
    f.sample(
        prefix,
        [0x501, 0x502, 0x503, 0x504, 0x505],
        t[5..].first_chunk_mut().unwrap(),
    );
    row(5, &t[4..], transcript);
    if suffix(&mut transcript[64 + 6 * ROW..64 + 8 * ROW]) {
        return 0;
    }
    // Rows 6 and 7 share the same buffer. The two advanced entries
    // in slots 7 and 8 become columns 3 and 4 of the final row.
    let (head, tail) = t.split_at_mut(7);
    let filled = f.bridge(
        prefix,
        saved,
        head[4..].first_chunk_mut().unwrap(),
        tail.first_chunk_mut().unwrap(),
    );
    row(6, t, transcript);
    f.finish(
        prefix,
        hash,
        transcript.as_chunks::<KEY_RATE>().0.first_chunk().unwrap(),
        t[4..].first_chunk_mut().unwrap(),
        filled,
    );
    row(7, &t[4..], transcript);
    7 * KEY_RATE
}
#[inline(never)]
#[target_feature(enable = "sha3")]
fn permute5(x: &mut Five) {
    #[cfg(test)]
    super::super::tests::record_five();
    // SAFETY: the size, alignment and offsets are asserted above. x27
    // advances in 256-byte groups. Its low 11 bits after each group
    // are 1536, 1792, 0, 256, 512 and 768. The only branches are the
    // loop and midpoint tests. The last spill ends at byte 2848.
    // x18, x19, the frame pointer and SP are untouched.
    #[allow(unsafe_code)]
    unsafe {
        core::arch::asm!(r#"
        // The scalar allocation matches the three-state kernel. At
        // each round boundary v0..v24 hold the active pair, x0..x17
        // and x20..x22 hold the 21 unspilled scalar words in order.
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
        add x26,x28,#1280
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

        add x27,x28,#1280
        ldr x28,[x28,#568]
        stp x24,x28,[x26,#16]
        2:
        .irp ofs,0,16,32,48
        // Scalar theta and the first vector round.
        eor x23,x23,x0
        eor3 v25.16b, v0.16b, v5.16b, v10.16b
        eor3 v27.16b, v1.16b, v6.16b, v11.16b
        eor x23,x23,x7
        eor3 v28.16b, v2.16b, v7.16b, v12.16b
        eor x23,x23,x12
        eor3 v29.16b, v3.16b, v8.16b, v13.16b
        eor x23,x23,x17
        eor3 v26.16b, v4.16b, v9.16b, v14.16b
        eor x24,x24,x4
        eor3 v25.16b, v25.16b, v15.16b, v20.16b
        eor x24,x24,x8
        eor3 v27.16b, v27.16b, v16.16b, v21.16b
        eor x24,x24,x13
        eor3 v28.16b, v28.16b, v17.16b, v22.16b
        eor x24,x24,x28
        eor3 v29.16b, v29.16b, v18.16b, v23.16b
        eor x25,x1,x5
        eor3 v26.16b, v26.16b, v19.16b, v24.16b
        eor x25,x25,x9
        rax1 v30.2d, v26.2d, v27.2d
        eor x25,x25,x14
        rax1 v31.2d, v25.2d, v28.2d
        eor x25,x25,x20
        rax1 v27.2d, v27.2d, v29.2d
        eor x26,x2,x6
        rax1 v28.2d, v28.2d, v26.2d
        eor x26,x26,x10
        rax1 v29.2d, v29.2d, v25.2d
        eor x26,x26,x15
        xar v25.2d, v2.2d, v27.2d, #2
        eor x26,x26,x21
        xar v6.2d, v6.2d, v31.2d, #20
        eor x28,x3,x11
        xar v26.2d, v8.2d, v28.2d, #9
        eor x28,x28,x16
        xar v2.2d, v12.2d, v27.2d, #21
        eor x28,x28,x22
        xar v8.2d, v16.2d, v31.2d, #19
        ldr x30,[x27,#(8+\ofs)]
        xar v16.2d, v7.2d, v27.2d, #58
        eor x28,x28,x30
        xar v12.2d, v13.2d, v28.2d, #39
        eor x30,x28,x24,ror #63
        xar v7.2d, v10.2d, v30.2d, #61
        eor x24,x24,x26,ror #63
        xar v13.2d, v19.2d, v29.2d, #56
        eor x26,x26,x23,ror #63
        xar v10.2d, v3.2d, v28.2d, #36
        eor x23,x23,x25,ror #63
        xar v19.2d, v23.2d, v28.2d, #8
        eor x25,x25,x28,ror #63
        xar v23.2d, v15.2d, v30.2d, #23
        // Scalar rho and pi, with column corrections folded in.
        eor x28,x3,x26
        xar v3.2d, v18.2d, v28.2d, #43
        ror x28,x28,#37
        xar v15.2d, v1.2d, v31.2d, #63
        eor x3,x0,x30
        xar v18.2d, v17.2d, v27.2d, #49
        eor x0,x2,x25
        xar v17.2d, v11.2d, v31.2d, #54
        ror x0,x0,#36
        xar v11.2d, v9.2d, v29.2d, #44
        eor x2,x15,x25
        xar v9.2d, v22.2d, v27.2d, #3
        ror x2,x2,#43
        xar v22.2d, v14.2d, v29.2d, #25
        eor x15,x14,x24
        xar v14.2d, v20.2d, v30.2d, #46
        ror x15,x15,#49
        xar v20.2d, v4.2d, v29.2d, #37
        eor x14,x8,x23
        xar v4.2d, v24.2d, v29.2d, #50
        ror x14,x14,#54
        xar v24.2d, v21.2d, v31.2d, #62
        eor x8,x22,x26
        xar v21.2d, v5.2d, v30.2d, #28
        ror x8,x8,#50
        eor v5.16b, v0.16b, v30.16b
        eor x22,x1,x24
        ldr q31,[x27,#(96+2*\ofs)]
        ror x22,x22,#2
        bcax v0.16b, v5.16b, v2.16b, v6.16b
        eor x1,x9,x24
        bcax v1.16b, v6.16b, v3.16b, v2.16b
        ror x1,x1,#21
        bcax v2.16b, v2.16b, v4.16b, v3.16b
        eor x9,x10,x25
        bcax v3.16b, v3.16b, v5.16b, v4.16b
        bcax v4.16b, v4.16b, v6.16b, v5.16b
        ror x9,x9,#39
        bcax v5.16b, v10.16b, v7.16b, v11.16b
        eor x10,x16,x26
        bcax v6.16b, v11.16b, v8.16b, v7.16b
        ror x10,x10,#56
        bcax v7.16b, v7.16b, v9.16b, v8.16b
        eor x16,x21,x25
        bcax v8.16b, v8.16b, v10.16b, v9.16b
        ror x16,x16,#8
        bcax v9.16b, v9.16b, v11.16b, v10.16b
        eor x21,x12,x30
        bcax v10.16b, v15.16b, v12.16b, v16.16b
        ror x21,x21,#23
        bcax v11.16b, v16.16b, v13.16b, v12.16b
        eor x12,x5,x24
        bcax v12.16b, v12.16b, v14.16b, v13.16b
        ror x12,x12,#58
        bcax v13.16b, v13.16b, v15.16b, v14.16b
        eor x24,x20,x24
        bcax v14.16b, v14.16b, v16.16b, v15.16b
        ror x24,x24,#3
        bcax v15.16b, v20.16b, v17.16b, v21.16b
        eor x5,x7,x30
        bcax v16.16b, v21.16b, v18.16b, v17.16b
        ror x5,x5,#61
        bcax v17.16b, v17.16b, v19.16b, v18.16b
        eor x20,x11,x26
        bcax v18.16b, v18.16b, v20.16b, v19.16b
        ror x20,x20,#25
        bcax v19.16b, v19.16b, v21.16b, v20.16b
        eor x7,x4,x23
        bcax v20.16b, v25.16b, v22.16b, v26.16b
        ror x7,x7,#20
        bcax v21.16b, v26.16b, v23.16b, v22.16b
        eor x11,x17,x30
        bcax v22.16b, v22.16b, v24.16b, v23.16b
        ror x11,x11,#46
        bcax v23.16b, v23.16b, v25.16b, v24.16b
        ldp x17,x4,[x27,#(0+\ofs)]
        bcax v24.16b, v24.16b, v26.16b, v25.16b
        eor x17,x17,x30
        eor v0.16b,v0.16b,v31.16b
        ror x17,x17,#28
        // Begin the second vector round while scalar rho finishes.
        eor3 v25.16b, v0.16b, v5.16b, v10.16b
        eor x4,x4,x26
        eor3 v27.16b, v1.16b, v6.16b, v11.16b
        ror x4,x4,#44
        eor3 v28.16b, v2.16b, v7.16b, v12.16b
        eor x30,x6,x25
        eor3 v29.16b, v3.16b, v8.16b, v13.16b
        ror x30,x30,#9
        eor3 v26.16b, v4.16b, v9.16b, v14.16b
        eor x6,x13,x23
        eor3 v25.16b, v25.16b, v15.16b, v20.16b
        ror x6,x6,#19
        eor3 v27.16b, v27.16b, v16.16b, v21.16b
        ldp x13,x26,[x27,#(16+\ofs)]
        eor3 v28.16b, v28.16b, v17.16b, v22.16b
        eor x26,x26,x23
        eor3 v29.16b, v29.16b, v18.16b, v23.16b
        ror x26,x26,#62
        eor3 v26.16b, v26.16b, v19.16b, v24.16b
        eor x13,x13,x23
        rax1 v30.2d, v26.2d, v27.2d
        ror x13,x13,#63
        rax1 v31.2d, v25.2d, v28.2d
        // Scalar chi. Both spill loads precede the overlapping stores.
        bic x25,x4,x0
        rax1 v27.2d, v27.2d, v29.2d
        eor x25,x24,x25
        rax1 v28.2d, v28.2d, v26.2d
        bic x23,x5,x4
        rax1 v29.2d, v29.2d, v25.2d
        eor x23,x0,x23
        xar v25.2d, v2.2d, v27.2d, #2
        .if \ofs == 48
        stp x23,x25,[x27,#256]
        .else
        stp x23,x25,[x27,#(16+\ofs)]
        .endif
        xar v6.2d, v6.2d, v31.2d, #20
        bic x25,x6,x5
        xar v26.2d, v8.2d, v28.2d, #9
        eor x4,x4,x25
        xar v2.2d, v12.2d, v27.2d, #21
        bic x25,x24,x6
        xar v8.2d, v16.2d, v31.2d, #19
        eor x5,x5,x25
        xar v16.2d, v7.2d, v27.2d, #58
        bic x25,x0,x24
        xar v12.2d, v13.2d, v28.2d, #39
        eor x6,x6,x25
        xar v7.2d, v10.2d, v30.2d, #61
        xar v13.2d, v19.2d, v29.2d, #56
        bic x25,x1,x7
        xar v10.2d, v3.2d, v28.2d, #36
        eor x0,x3,x25
        xar v19.2d, v23.2d, v28.2d, #8
        bic x25,x2,x1
        xar v23.2d, v15.2d, v30.2d, #23
        eor x24,x7,x25
        xar v3.2d, v18.2d, v28.2d, #43
        bic x25,x8,x2
        xar v15.2d, v1.2d, v31.2d, #63
        eor x1,x1,x25
        xar v18.2d, v17.2d, v27.2d, #49
        bic x25,x3,x8
        xar v17.2d, v11.2d, v31.2d, #54
        eor x2,x2,x25
        xar v11.2d, v9.2d, v29.2d, #44
        bic x25,x7,x3
        xar v9.2d, v22.2d, v27.2d, #3
        eor x3,x8,x25
        xar v22.2d, v14.2d, v29.2d, #25
        bic x25,x9,x12
        xar v14.2d, v20.2d, v30.2d, #46
        eor x7,x13,x25
        xar v20.2d, v4.2d, v29.2d, #37
        bic x25,x10,x9
        xar v4.2d, v24.2d, v29.2d, #50
        eor x8,x12,x25
        xar v24.2d, v21.2d, v31.2d, #62
        bic x25,x11,x10
        xar v21.2d, v5.2d, v30.2d, #28
        eor x9,x9,x25
        eor v5.16b, v0.16b, v30.16b
        bic x25,x13,x11
        ldr q31,[x27,#(112+2*\ofs)]
        eor x10,x10,x25
        bcax v0.16b, v5.16b, v2.16b, v6.16b
        bic x25,x12,x13
        bcax v1.16b, v6.16b, v3.16b, v2.16b
        eor x11,x11,x25
        bcax v2.16b, v2.16b, v4.16b, v3.16b
        bic x25,x14,x17
        bcax v3.16b, v3.16b, v5.16b, v4.16b
        eor x12,x28,x25
        bcax v4.16b, v4.16b, v6.16b, v5.16b
        bic x25,x15,x14
        bcax v5.16b, v10.16b, v7.16b, v11.16b
        eor x13,x17,x25
        bcax v6.16b, v11.16b, v8.16b, v7.16b
        bic x25,x16,x15
        bcax v7.16b, v7.16b, v9.16b, v8.16b
        eor x14,x14,x25
        bcax v8.16b, v8.16b, v10.16b, v9.16b
        bic x25,x28,x16
        bcax v9.16b, v9.16b, v11.16b, v10.16b
        eor x15,x15,x25
        bcax v10.16b, v15.16b, v12.16b, v16.16b
        bic x25,x17,x28
        bcax v11.16b, v16.16b, v13.16b, v12.16b
        eor x16,x16,x25
        bcax v12.16b, v12.16b, v14.16b, v13.16b
        bic x25,x20,x30
        bcax v13.16b, v13.16b, v15.16b, v14.16b
        eor x17,x22,x25
        bcax v14.16b, v14.16b, v16.16b, v15.16b
        bic x25,x21,x20
        bcax v15.16b, v20.16b, v17.16b, v21.16b
        eor x28,x30,x25
        bcax v16.16b, v21.16b, v18.16b, v17.16b
        .if \ofs == 48
        stp x24,x28,[x27,#272]
        .else
        stp x24,x28,[x27,#(32+\ofs)]
        .endif
        bcax v17.16b, v17.16b, v19.16b, v18.16b
        bic x25,x26,x21
        bcax v18.16b, v18.16b, v20.16b, v19.16b
        eor x20,x20,x25
        bcax v19.16b, v19.16b, v21.16b, v20.16b
        bic x25,x22,x26
        bcax v20.16b, v25.16b, v22.16b, v26.16b
        eor x21,x21,x25
        bcax v21.16b, v26.16b, v23.16b, v22.16b
        bic x25,x30,x22
        bcax v22.16b, v22.16b, v24.16b, v23.16b
        eor x22,x26,x25
        bcax v23.16b, v23.16b, v25.16b, v24.16b
        ldr x30,[x27,#(224+\ofs/2)]
        bcax v24.16b, v24.16b, v26.16b, v25.16b
        eor x0,x0,x30
        eor v0.16b,v0.16b,v31.16b
        .endr
        add x27,x27,#256
        and x30,x27,#2047
        cmp x30,#768
        b.eq 4f
        cbnz x30,2b
        // At the midpoint the scalar state stays live in registers.
        sub x30,x27,#2048
        stp q0,q1,[x30,#0]
        stp q2,q3,[x30,#32]
        stp q4,q5,[x30,#64]
        stp q6,q7,[x30,#96]
        stp q8,q9,[x30,#128]
        stp q10,q11,[x30,#160]
        stp q12,q13,[x30,#192]
        stp q14,q15,[x30,#224]
        stp q16,q17,[x30,#256]
        stp q18,q19,[x30,#288]
        stp q20,q21,[x30,#320]
        stp q22,q23,[x30,#352]
        str q24,[x30,#384]
        add x30,x30,#608
        ldp q0,q1,[x30,#0]
        ldp q2,q3,[x30,#32]
        ldp q4,q5,[x30,#64]
        ldp q6,q7,[x30,#96]
        ldp q8,q9,[x30,#128]
        ldp q10,q11,[x30,#160]
        ldp q12,q13,[x30,#192]
        ldp q14,q15,[x30,#224]
        ldp q16,q17,[x30,#256]
        ldp q18,q19,[x30,#288]
        ldp q20,q21,[x30,#320]
        ldp q22,q23,[x30,#352]
        ldr q24,[x30,#384]
        b 2b
        4:
        // Save the second pair and the completed scalar state.
        sub x26,x27,#2816
        add x30,x26,#608
        stp q0,q1,[x30,#0]
        stp q2,q3,[x30,#32]
        stp q4,q5,[x30,#64]
        stp q6,q7,[x30,#96]
        stp q8,q9,[x30,#128]
        stp q10,q11,[x30,#160]
        stp q12,q13,[x30,#192]
        stp q14,q15,[x30,#224]
        stp q16,q17,[x30,#256]
        stp q18,q19,[x30,#288]
        stp q20,q21,[x30,#320]
        stp q22,q23,[x30,#352]
        str q24,[x30,#384]
        stp x0,x24,[x26,#400]
        stp x1,x2,[x26,#416]
        stp x3,x23,[x26,#432]
        stp x4,x5,[x26,#448]
        str x6,[x26,#464]
        ldr x30,[x27,#8]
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

/// Expand the first five columns of a helper's row.
#[target_feature(enable = "sha3")]
pub(in super::super) fn columns(prefix: &State1600, row: usize, out: &mut [[i32; N]; 5]) {
    let nonces = [0, 1, 2, 3, 4].map(|col| ((row << 8) | col) as u64);
    Five::new().sample(prefix, nonces, out);
}

#[target_feature(enable = "sha3")]
pub(in super::super) fn head(
    prefix: &State1600,
    hash: &mut State1600,
    mu: &mut HashBlocks<'_>,
    out: &mut [[i32; N]; 8],
    middle: &mut [[[i32; N]; 7]; 2],
) {
    let mut f = Five::new();
    f.scalar = *hash;
    f.with_message(prefix, mu, [0, 1, 2, 3], out.first_chunk_mut().unwrap());
    f.with_message(
        prefix,
        mu,
        [4, 5, 6, 0x106],
        out[4..].first_chunk_mut().unwrap(),
    );
    for (i, entries) in middle.iter_mut().enumerate() {
        let a = ((4 + i) << 8) as u64;
        f.with_message(
            prefix,
            mu,
            [a, a + 1, a + 2, a + 3],
            entries.first_chunk_mut().unwrap(),
        );
        super::triple::sample(prefix, &[a + 4, a + 5, a + 6], &mut entries[4..]);
    }
    *hash = f.scalar;
}

#[cfg(test)]
mod tests {
    use super::super::super::super::matrix_entry;
    use super::super::super::{absorb, has_sha3, matrix_prefix, read_tail};
    use super::*;
    use keccak::Keccak;

    #[target_feature(enable = "sha3")]
    fn compare(mut input: [State1600; 5]) {
        let mut five = Five::new();
        five.first = super::super::load(input.first_chunk::<2>().unwrap());
        five.second = super::super::load(input[2..].first_chunk::<2>().unwrap());
        five.scalar = input[4];
        five.final_spills.fill(!0);
        for group in &mut five.groups {
            group[..10].fill(!0);
        }
        for _ in 0..2 {
            Keccak::new().with_f1600(|f| input.iter_mut().for_each(f));
            permute5(&mut five);
            let mut got = [[0; 25]; 5];
            super::super::store(got.first_chunk_mut::<2>().unwrap(), five.first);
            super::super::store(got[2..].first_chunk_mut::<2>().unwrap(), five.second);
            got[4] = five.scalar;
            assert_eq!(got, input);
            for (actual, expected) in five.groups.iter().zip(GROUPS) {
                assert_eq!(actual[10..], expected[10..]);
            }
            assert_eq!(five.gap, 0);
            assert_eq!(five.pad, [0; 34]);
        }
    }

    #[test]
    fn all_five_states_match_keccak_including_capacity_and_spills() {
        if !has_sha3() {
            return;
        }
        let mut seed = 0x1234_eb90_18cf_7f34u64;
        for bit in 0..1600 {
            let mut input = [[0; 25]; 5];
            for (lane, words) in input.iter_mut().enumerate() {
                let pos = (bit + lane * 311) % 1600;
                words[pos / 64] = 1 << (pos % 64);
            }
            // SAFETY: this test returns early on machines without SHA3.
            #[allow(unsafe_code)]
            unsafe {
                compare(input);
                compare(core::array::from_fn(|_| {
                    core::array::from_fn(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        seed
                    })
                }));
            }
        }
    }

    /// Consume either the saved rate itself or only future permutations.
    fn reference(mut state: State1600, saved: bool) -> [i32; N] {
        let mut entry = [0; N];
        let mut got = if saved {
            read_tail(&state, 0, &mut entry)
        } else {
            0
        };
        Keccak::new().with_f1600(|f| {
            while got < N {
                f(&mut state);
                got += read_tail(&state, 0, &mut entry[got..]);
            }
        });
        entry
    }

    #[test]
    fn forced_refills_leave_all_seven_commitment_blocks_unchanged() {
        if !has_sha3() {
            return;
        }
        let rho = core::array::from_fn(|i| (13 * i + 9) as u8);
        let prefix = matrix_prefix(&rho);
        let mut states = [[13; 25], [29; 25]];
        let mut initial = states;
        let mut expected = [0x604, 0x605, 0x606].map(|nonce| start(&prefix, nonce));
        Keccak::new().with_f1600(|f| {
            for state in initial.iter_mut().chain(&mut expected) {
                f(state);
            }
        });
        let blocks = core::array::from_fn(|j| core::array::from_fn(|i| (97 * j + i) as u8));
        let mut expected_hash = [37; 25];
        Keccak::new().with_f1600(|f| {
            for block in &blocks {
                absorb(&mut expected_hash, block);
                f(&mut expected_hash);
            }
        });
        // SAFETY: the feature check covers each kernel entry below.
        #[allow(unsafe_code)]
        unsafe {
            let saved = open(&prefix, &mut states);
            assert_eq!(states, initial);
            assert_eq!(saved, expected);
            for reject in 0..=3 {
                let mut frame = Five::new();
                let mut early = saved;
                if reject < 3 {
                    early[reject] = [!0; 25];
                }
                let mut tail = [[-1; N]; 3];
                let mut out = [[-1; N]; 7];
                let mut fill = frame.bridge(
                    &prefix,
                    &early,
                    &mut tail,
                    out[3..].first_chunk_mut().unwrap(),
                );
                assert_eq!(tail, early.map(|s| reference(s, true)));
                // Discard four rates of one stream. Its single scheduled
                // rate must then be followed by independent refills.
                let mut advanced = [[0; 25]; 2];
                super::super::store(&mut advanced, frame.second);
                let missing = reject % 2;
                fill[3 + missing] = 0;
                let mut hash = [37; 25];
                frame.finish(&prefix, &mut hash, &blocks, &mut out, fill);
                assert_eq!(hash, expected_hash);
                for (col, entry) in out.iter().enumerate() {
                    let want = if col == 3 + missing {
                        reference(advanced[missing], false)
                    } else {
                        matrix_entry(&rho, 7, col).coeffs
                    };
                    assert_eq!(*entry, want, "column {col}");
                }
            }
        }
    }
}
