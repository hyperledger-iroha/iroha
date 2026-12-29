//! Exercise Graviola's unmodified AArch64 digest reduction and affine X negation.
//! The test assembles the module tree from three verified Cargo sources.

use std::io::{self, BufRead};

mod low {
    #[macro_use]
    #[allow(unused_macros)]
    mod macros;
    pub(crate) mod aarch64 {
        pub(crate) mod bignum_mod_n25519;
        pub(crate) mod bignum_neg_p25519;
    }
}

fn words<const N: usize>(row: &str) -> [u64; N] {
    assert!(row.is_ascii() && row.len() == N * 16);
    std::array::from_fn(|i| {
        u64::from_le_bytes(std::array::from_fn(|j| {
            let k = i * 16 + 2 * j;
            u8::from_str_radix(&row[k..k + 2], 16).expect("hexadecimal byte")
        }))
    })
}

fn main() {
    for row in io::stdin().lock().lines() {
        let row = row.expect("digest or coordinate row");
        let mut output = [0xa5a5a5a5a5a5a5a5; 4];
        if let Some(raw) = row.strip_prefix("x ") {
            let input = words::<4>(raw);
            let modulus = [u64::MAX - 18, u64::MAX, u64::MAX, u64::MAX >> 1];
            assert!(input.iter().rev().lt(modulus.iter().rev()));
            low::aarch64::bignum_neg_p25519::bignum_neg_p25519(&mut output, &input);
        } else {
            let input = words::<8>(&row);
            low::aarch64::bignum_mod_n25519::bignum_mod_n25519(&mut output, &input);
        }
        for word in output {
            for byte in word.to_le_bytes() {
                print!("{byte:02x}");
            }
        }
        println!();
    }
}
