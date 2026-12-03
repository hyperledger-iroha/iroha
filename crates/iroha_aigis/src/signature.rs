//! Key derivation, signing, verification, and canonical signature encoding.

use std::array;

use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::{
    PUBLIC_KEY_BYTES, SEED_BYTES, SIGNATURE_BYTES,
    math::{
        BETA1, BETA2, D, GAMMA1, GAMMA2, K, L, Matrix, N, Poly, centered, decompose, multiply, ntt,
        power2round, row_product,
    },
    sampling::{challenge, expand, mask, matrix, noise_vectors},
    valid_public_key,
};

const OMEGA: usize = 96;
const Z_BYTES: usize = L * N * 18 / 8;
const CHALLENGE_OFFSET: usize = Z_BYTES + OMEGA + K;

#[derive(ZeroizeOnDrop)]
struct ExpandedKey {
    key: [u8; 32],
    s1: [Poly; L],
    s2: [Poly; K],
    t0: [Poly; K],
}

fn derive(seed: &[u8; SEED_BYTES]) -> Option<([u8; PUBLIC_KEY_BYTES], Matrix, ExpandedKey)> {
    let mut material = Zeroizing::new([0; 96]);
    expand(&[seed], material.as_mut());
    let rho = &material[32..64];
    let matrix = matrix(rho)?;
    let (s1, s2) = noise_vectors(&material[..32])?;
    let mut key = ExpandedKey {
        key: material[64..].try_into().expect("32-byte signing seed"),
        s1: s1.map(ntt),
        s2,
        t0: [[0; N]; K],
    };
    let mut pk = [0; PUBLIC_KEY_BYTES];
    pk[..32].copy_from_slice(rho);
    for (row, out) in pk[32..].chunks_exact_mut(N).enumerate() {
        let transformed = Zeroizing::new(row_product(&matrix[row], &key.s1));
        for (i, high) in out.iter_mut().enumerate() {
            (*high, key.t0[row][i]) = power2round(transformed[i] + key.s2[row][i]);
        }
        key.s2[row] = ntt(key.s2[row]);
        key.t0[row] = ntt(key.t0[row]);
    }
    valid_public_key(&pk).then_some((pk, matrix, key))
}

/// Derive the public key, returning `None` if sampling exhausts its reference bounds or yields an inadmissible key.
pub fn public_key(seed: &[u8; SEED_BYTES]) -> Option<[u8; PUBLIC_KEY_BYTES]> {
    Some(derive(seed)?.0)
}

fn transcript(pk: &[u8], context: &[u8], message: &[u8]) -> [u8; 48] {
    let mut tr = [0; 48];
    expand(&[pk], &mut tr);
    let mut mu = [0; 48];
    expand(&[&tr, &[0, context.len() as u8], context, message], &mut mu);
    mu
}

/// Sign with PQMagic's empty context. Returns `None` if a reference sampler or the mask nonce space is exhausted.
pub fn sign(seed: &[u8; SEED_BYTES], message: &[u8]) -> Option<[u8; SIGNATURE_BYTES]> {
    sign_with_context(seed, &[], message)
}

fn sign_with_context(
    seed: &[u8; SEED_BYTES],
    context: &[u8],
    message: &[u8],
) -> Option<[u8; SIGNATURE_BYTES]> {
    let (pk, matrix, key) = derive(seed)?;
    let mu = transcript(&pk, context, message);
    for nonce in (0..=u16::MAX).step_by(L) {
        let y = Zeroizing::new(array::from_fn::<Poly, L, _>(|i| {
            mask(&key.key, &mu, nonce + i as u16)
        }));
        let y_hat = Zeroizing::new((*y).map(ntt));
        let w = Zeroizing::new(array::from_fn::<Poly, K, _>(|row| {
            row_product(&matrix[row], &y_hat)
        }));
        let high = Zeroizing::new(w.map(|row| row.map(|x| decompose(x).0)));
        let c = challenge(&mu, &high)?;
        let c_hat = ntt(c);
        let z = Zeroizing::new(array::from_fn::<Poly, L, _>(|row| {
            let cs1 = Zeroizing::new(multiply(&c_hat, &key.s1[row]));
            array::from_fn(|i| centered(y[row][i] + cs1[i]))
        }));
        if z.iter().flatten().any(|x| x.abs() >= GAMMA1 - BETA1) {
            continue;
        }
        if let Some(hints) = make_hints(&key, &c_hat, &w, &high) {
            return Some(pack_signature(&z, &hints, &c));
        }
    }
    None
}

fn make_hints(
    key: &ExpandedKey,
    c_hat: &Poly,
    w: &[Poly; K],
    high: &[Poly; K],
) -> Option<[u8; OMEGA + K]> {
    let mut hints = [0; OMEGA + K];
    let mut count = 0;
    for row in 0..K {
        let cs2 = Zeroizing::new(multiply(c_hat, &key.s2[row]));
        let ct0 = Zeroizing::new(multiply(c_hat, &key.t0[row]));
        for i in 0..N {
            let r = w[row][i] - cs2[i];
            let (r1, r0) = decompose(r);
            if r1 != high[row][i] || r0.abs() >= GAMMA2 - BETA2 || centered(ct0[i]).abs() >= GAMMA2
            {
                return None;
            }
            if decompose(r + ct0[i]).0 != r1 {
                if count == OMEGA {
                    return None;
                }
                hints[count] = i as u8;
                count += 1;
            }
        }
        hints[OMEGA + row] = count as u8;
    }
    Some(hints)
}

fn pack_signature(z: &[Poly; L], hints: &[u8; OMEGA + K], c: &Poly) -> [u8; SIGNATURE_BYTES] {
    let mut signature = [0; SIGNATURE_BYTES];
    for (coeffs, dst) in z
        .iter()
        .flat_map(|poly| poly.as_chunks::<4>().0)
        .zip(signature[..Z_BYTES].as_chunks_mut::<9>().0)
    {
        let packed = coeffs
            .iter()
            .rev()
            .fold(0u128, |acc, &x| (acc << 18) | (GAMMA1 - 1 - x) as u128);
        dst.copy_from_slice(&packed.to_le_bytes()[..9]);
    }
    signature[Z_BYTES..CHALLENGE_OFFSET].copy_from_slice(hints);
    let mut signs = 0u64;
    let mut count = 0;
    for (i, &coeff) in c.iter().enumerate() {
        if coeff != 0 {
            signature[CHALLENGE_OFFSET + i / 8] |= 1 << (i % 8);
            signs |= u64::from(coeff < 0) << count;
            count += 1;
        }
    }
    signature[SIGNATURE_BYTES - 8..].copy_from_slice(&signs.to_le_bytes());
    signature
}

struct ParsedSignature {
    z_hat: [Poly; L],
    hints: [[bool; N]; K],
    c: Poly,
}

fn unpack_signature(sig: &[u8; SIGNATURE_BYTES]) -> Option<ParsedSignature> {
    let mut z_hat = [[0; N]; L];
    for (poly, src) in z_hat
        .iter_mut()
        .zip(sig[..Z_BYTES].chunks_exact(Z_BYTES / L))
    {
        for (coeffs, chunk) in poly
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<9>().0)
        {
            let mut word = [0; 16];
            word[..9].copy_from_slice(chunk);
            let mut packed = u128::from_le_bytes(word);
            for x in coeffs {
                *x = GAMMA1 - 1 - (packed & 0x3ffff) as i32;
                if x.abs() >= GAMMA1 - BETA1 {
                    return None;
                }
                packed >>= 18;
            }
        }
        *poly = ntt(*poly);
    }
    let mut hints = [[false; N]; K];
    let mut start = 0;
    let encoded = &sig[Z_BYTES..CHALLENGE_OFFSET];
    for (row, &end) in hints.iter_mut().zip(&encoded[OMEGA..]) {
        let end = usize::from(end);
        let indices = encoded[..OMEGA].get(start..end)?;
        if indices.windows(2).any(|pair| pair[0] >= pair[1]) {
            return None;
        }
        for &i in indices {
            row[usize::from(i)] = true;
        }
        start = end;
    }
    if encoded[start..OMEGA].iter().any(|&x| x != 0) {
        return None;
    }
    let positions = &sig[CHALLENGE_OFFSET..SIGNATURE_BYTES - 8];
    if positions.iter().map(|b| b.count_ones()).sum::<u32>() != 60 {
        return None;
    }
    let mut signs = u64::from_le_bytes(sig.last_chunk::<8>()?.to_owned());
    if signs >> 60 != 0 {
        return None;
    }
    let c = array::from_fn(|i| {
        if (positions[i / 8] >> (i % 8)) & 1 == 0 {
            return 0;
        }
        let coeff = 1 - 2 * (signs & 1) as i32;
        signs >>= 1;
        coeff
    });
    Some(ParsedSignature { z_hat, hints, c })
}

/// Verify an exact-width public key and canonical detached signature over the message.
pub fn verify(public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    verify_with_context(public_key, &[], message, signature)
}

fn verify_with_context(pk: &[u8], context: &[u8], message: &[u8], sig: &[u8]) -> bool {
    if !valid_public_key(pk) {
        return false;
    }
    let Ok(sig) = sig.try_into() else {
        return false;
    };
    let Some(parsed) = unpack_signature(sig) else {
        return false;
    };
    let Some(matrix) = matrix(&pk[..32]) else {
        return false;
    };
    let c_hat = ntt(parsed.c);
    let high = array::from_fn(|row| {
        let az = row_product(&matrix[row], &parsed.z_hat);
        let t = ntt(array::from_fn(|i| i32::from(pk[32 + row * N + i]) << D));
        let ct = multiply(&c_hat, &t);
        array::from_fn(|i| {
            let (high, low) = decompose(az[i] - ct[i]);
            if parsed.hints[row][i] {
                (high + if low > 0 { 1 } else { -1 }).rem_euclid(6)
            } else {
                high
            }
        })
    });
    challenge(&transcript(pk, context, message), &high) == Some(parsed.c)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIRST: &[u8] = include_bytes!("../tests/fixtures/sm3-2-0.bin");
    const SECOND: &[u8] = include_bytes!("../tests/fixtures/sm3-2-1.bin");

    #[test]
    fn upstream_sm3_parameter_two_vectors() {
        for bytes in [FIRST, SECOND] {
            let (seed, bytes) = bytes.split_first_chunk::<32>().unwrap();
            let (ctx, bytes) = bytes.split_at(5);
            let (message, bytes) = bytes.split_at(59);
            let (pk, signature) = bytes.split_at(PUBLIC_KEY_BYTES);
            assert_eq!(&public_key(seed).unwrap(), pk);
            assert!(verify_with_context(pk, ctx, message, signature));
            assert_eq!(&sign_with_context(seed, ctx, message).unwrap(), signature);
            assert!(!verify(pk, message, signature));
        }
    }

    #[test]
    fn pinned_reference_empty_context_vector() {
        let fixture = include_bytes!("../tests/fixtures/empty-context.bin");
        let (pk, sig) = fixture.split_at(PUBLIC_KEY_BYTES);
        let seed = array::from_fn(|i| i as u8);
        let message = b"Iroha Aigis-Sig2 SM3";
        assert_eq!(&public_key(&seed).unwrap(), pk);
        assert_eq!(&sign(&seed, message).unwrap(), sig);
        assert!(verify(pk, message, sig));
    }

    #[test]
    fn signatures_bind_key_message_and_canonical_representation() {
        let seed = [29; 32];
        let pk = public_key(&seed).unwrap();
        let message = b"";
        let sig = sign(&seed, message).unwrap();
        assert!(verify(&pk, message, &sig));
        assert!(!verify(&public_key(&[28; 32]).unwrap(), message, &sig));
        assert!(!verify(&pk, b"changed", &sig));
        assert!(!verify(&pk[..1311], message, &sig));
        assert!(!verify(&pk, message, &sig[1..]));
        let mut malformed = sig;
        malformed[SIGNATURE_BYTES - 1] |= 128;
        assert!(!verify(&pk, message, &malformed));
        malformed = sig;
        malformed[Z_BYTES + OMEGA] = 97;
        assert!(!verify(&pk, message, &malformed));
        malformed = sig;
        malformed[CHALLENGE_OFFSET] ^= 1;
        assert!(!verify(&pk, message, &malformed));
    }
}
