//! Public-input comparison for Iroha's 64-bit strict point field and Fiat kernels.
//! Each line is a hex key followed by two comma-separated tight limb vectors.

use std::io::{self, BufRead};

use fiat_crypto::curve25519_64::{
    fiat_25519_add, fiat_25519_carry, fiat_25519_carry_mul, fiat_25519_carry_square,
    fiat_25519_from_bytes, fiat_25519_loose_field_element as Loose, fiat_25519_opp, fiat_25519_sub,
    fiat_25519_tight_field_element as Tight, fiat_25519_to_bytes,
};
use iroha_crypto::ed25519_public_key_is_valid;

#[path = "../../../crates/iroha_crypto/src/signature/ed25519/strict_point/field.rs"]
mod field;

fn limbs(s: &str) -> Tight {
    let a: [u64; 5] = s
        .split(',')
        .map(|x| x.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert!(a.iter().all(|&v| v <= 1 << 51));
    Tight(a)
}

fn bytes(x: &Tight) -> [u8; 32] {
    let mut v = [0; 32];
    fiat_25519_to_bytes(&mut v, x);
    v
}

fn show(x: &Tight) -> String {
    let digits = x.0.map(|n| n.to_string()).join(",");
    let hex: String = bytes(x).iter().map(|n| format!("{n:02x}")).collect();
    format!("{digits}:{hex}")
}

fn carry(x: &Loose) -> Tight {
    let mut out = Tight([0; 5]);
    fiat_25519_carry(&mut out, x);
    out
}

fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut fields = line.split('\t');
        let key = fields.next().unwrap();
        assert_eq!(key.len(), 64);
        let key: [u8; 32] =
            std::array::from_fn(|i| u8::from_str_radix(&key[2 * i..2 * i + 2], 16).unwrap());
        let x = limbs(fields.next().unwrap());
        let y = limbs(fields.next().unwrap());
        let mut encoded = key;
        encoded[31] &= 127;
        let mut p = Tight([0; 5]);
        fiat_25519_from_bytes(&mut p, &encoded);
        let mut sum = Loose([0; 5]);
        let mut diff = Loose([0; 5]);
        let mut neg = Loose([0; 5]);
        fiat_25519_add(&mut sum, &x, &y);
        fiat_25519_sub(&mut diff, &x, &y);
        fiat_25519_opp(&mut neg, &x);
        let mut mul = Tight([0; 5]);
        let mut sq = Tight([0; 5]);
        let a = Loose(x.0.map(|n| n * 3));
        let b = Loose(y.0.map(|n| n * 3));
        fiat_25519_carry_mul(&mut mul, &a, &b);
        fiat_25519_carry_square(&mut sq, &a);
        let mut power = Tight([1, 0, 0, 0, 0]);
        // Independent binary powering to compare with the addition chain.
        for bit in (0..252).rev() {
            let prev = Loose(power.0);
            fiat_25519_carry_square(&mut power, &prev);
            if bit != 1 {
                let prev = Loose(power.0);
                fiat_25519_carry_mul(&mut power, &prev, &Loose(x.0));
            }
        }
        let lhs = field::Fp::from_bytes(bytes(&x));
        let rhs = field::Fp::from_bytes(bytes(&y));
        assert!(lhs.pow_p58() == field::Fp::from_bytes(bytes(&power)));
        assert!(lhs + rhs == field::Fp::from_bytes(bytes(&carry(&sum))));
        assert!(lhs - rhs == field::Fp::from_bytes(bytes(&carry(&diff))));
        assert!(-lhs == field::Fp::from_bytes(bytes(&carry(&neg))));
        assert!(lhs * field::Fp::ONE == lhs);
        assert!(field::Fp::from_bytes(key) == field::Fp::from_bytes(bytes(&p)));
        let mut out = vec![
            ed25519_public_key_is_valid(&key).to_string(),
            (lhs == rhs).to_string(),
            (lhs == field::Fp::ZERO).to_string(),
        ];
        out.extend(
            [
                p,
                x,
                y,
                carry(&sum),
                carry(&diff),
                carry(&neg),
                carry(&a),
                mul,
                sq,
            ]
            .iter()
            .map(show),
        );
        out.push(bytes(&power).iter().map(|n| format!("{n:02x}")).collect());
        println!("{}", out.join("\t"));
    }
}
