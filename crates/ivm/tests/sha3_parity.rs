//! Check the SHA3 absorption helper's byte order and permutation against tiny-keccak.

#[test]
fn sha3_absorb_block_seeded_differential() {
    const SEED: u64 = 0x5a3b_10c0_0000_0001;
    let mut rng = SEED;
    let mut next = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };
    for case in 0..100_000 {
        let mut state = match case {
            0 => [0; 25],
            1 => [u64::MAX; 25],
            _ => std::array::from_fn(|_| next()),
        };
        let mut block = [0u8; 136];
        match case {
            0 => (),
            1 => block.fill(0xff),
            2..=1089 => block[(case - 2) / 8] = 1 << ((case - 2) % 8),
            _ => {
                for chunk in block.chunks_exact_mut(8) {
                    chunk.copy_from_slice(&next().to_le_bytes());
                }
            }
        }

        let mut expected = state;
        for (i, &byte) in block.iter().enumerate() {
            expected[i / 8] ^= u64::from(byte) << ((i % 8) * 8);
        }
        tiny_keccak::keccakf(&mut expected);
        ivm::sha3_absorb_block(&mut state, &block);
        assert_eq!(state, expected, "seed={SEED:#x} case={case}");
    }
}
