//! Public arithmetic vectors for the oversized checker.
//! Reference constants were computed with Python bigint arithmetic and hashlib.

use super::*;

fn coordinates() -> Vec<E> {
    (0..10).map(|i| E(3 * i + 2, 11 * i + 1)).collect()
}

#[test]
fn extension_arithmetic_and_encoding() {
    let a = E(Q - 2, Q - 3);
    let b = E(Q - 5, Q - 7);
    assert_eq!(a.times(b), E(157, 29));
    assert_eq!(E(0, 1).times(E(0, 1)), E(7, 0));
    assert_eq!(a.plus(b).minus(b), a);
    assert_eq!(a.minus(b), E(3, 4));
    let x = E(0x0706050403020100, 0x0f0e0d0c0b0a0908);
    assert_eq!(x.bytes(), std::array::from_fn(|i| i as u8));
    assert_eq!(pair(&x.bytes()), Ok(x));
    assert_eq!(pair(&a.bytes()), Ok(a));
    assert!(pair(&E(Q, 0).bytes()).is_err());
    assert!(pair(&E(0, Q).bytes()).is_err());
}

#[test]
fn hypercube_weights_are_low_bit_first() {
    let basis = chi(&coordinates());
    assert_eq!(basis.len(), 1024);
    assert_eq!(basis[0], E(0xe1f86f7617219fff, 0xa1299f37d77d6000));
    assert_eq!(basis[1], E(0xb255beaf9bfc6003, 0x295e93679de74001));
    assert_eq!(basis[10], E(0xf2028262133429ff, 0xa83c2f9c33c05e00));
    assert_eq!(basis[560], E(0x16d0940c4257df82, 0x5baaeecf98fac081));
    assert_eq!(basis[1023], E(0x7e55727d6b7f26bc, 0xe9da874ae82e45b5));
    assert_eq!(basis.into_iter().fold(E::ZERO, E::plus), E::ONE);
    let mut point = [E::ZERO; 10];
    point[1] = E::ONE;
    point[9] = E::ONE;
    let sparse = chi(&point);
    assert_eq!(sparse[514], E::ONE);
    assert_eq!(sparse.iter().filter(|&&x| x != E::ZERO).count(), 1);
}

#[test]
fn matrix_and_challenge_vectors() {
    let a = matrix();
    assert_eq!(a.len(), 1_196_032);
    assert!(a.iter().all(|&x| x < Q));
    assert_eq!(a[0], 0xbf998fddb09e1317);
    assert_eq!(a[1], 0xfe471f78533326cd);
    assert_eq!(a[5], 0xf8706b535a6af185);
    assert_eq!(a[6], 0x393c85f26a6bd7fb);
    assert_eq!(a[9343], 0x4c46703be3e04707);
    assert_eq!(a[9344], 0xabdfbfdd0834fb4f);
    assert_eq!(a[1_196_031], 0x0768929ec2d6f895);
    assert_eq!(
        draw(&[0; 48]),
        Ok(E(0xbfae8fc80259fbf7, 0x829a25d5affdfef8))
    );
}

#[test]
fn signed_encoding_and_linear_form() {
    assert_eq!(response(&[0; 6]), -(1i64 << 47));
    assert_eq!(response(&[0xff; 6]), (1i64 << 47) - 1);
    assert_eq!(response(&[255, 255, 255, 255, 255, 127]), -1);
    assert_eq!(response(&[0, 0, 0, 0, 0, 128]), 0);
    assert_eq!(response(&[1, 0, 0, 0, 0, 128]), 1);
    let beta = chi(&coordinates());
    let mut z = (0..9344i64)
        .map(|i| (127 * i + 3) * if i % 3 == 0 { -1 } else { 1 })
        .collect::<Vec<_>>();
    let expected = E(0xe749dcc9d49a2b86, 0x997944d9a88f2cf7);
    assert_eq!(linear(&beta, &z), expected);
    z[8192..].fill(-BIAS);
    assert_eq!(linear(&beta, &z), expected);
    z[8191] += 1;
    assert_eq!(linear(&beta, &z), expected.plus(beta[1023].scale(1 << 56)));
}

#[test]
fn row_includes_tail_and_signed_extrema() {
    let a = vec![Q - 1; D];
    let u = vec![Q - 1; COUNT];
    let mut c = vec![[255; 16]; COUNT];
    let mut z = vec![-BIAS; D];
    assert_eq!(row_residual(&a, &z, &u, &c, 15), 0x124000000003fc00);
    z.fill(BIAS - 1);
    assert_eq!(row_residual(&a, &z, &u, &c, 0), 0xedbfffff00042081);
    z[D - 1] -= 1;
    assert_eq!(row_residual(&a, &z, &u, &c, 0), 0xedbfffff00042082);
    c[COUNT - 1][15] -= 1;
    assert_eq!(row_residual(&a, &z, &u, &c, 15), 0xedbfffff00042081);
    assert_eq!(row_residual(&a, &z, &u, &c, 0), 0xedbfffff00042082);
}

#[test]
fn reject_bad_framing_and_noncanonical_fields() {
    let context = [1; 48];
    let blank = [0; 48];
    let mut point = [[0; 2]; 20];
    let mut body = vec![0; 1_945_616];
    assert_eq!(body.len(), BODY_BYTES);
    assert_eq!(
        check(&context, &blank, point, [0; 2], &body[1..]),
        Err("invalid byte-column body length")
    );
    body.push(0);
    assert_eq!(
        check(&context, &blank, point, [0; 2], &body),
        Err("invalid byte-column body length")
    );
    body.pop();
    point[19][1] = Q;
    assert_eq!(
        check(&context, &blank, point, [0; 2], &body),
        Err("noncanonical extension element")
    );
    point[19][1] = 0;
    assert_eq!(
        check(&context, &blank, point, [Q, 0], &body),
        Err("noncanonical extension element")
    );
    let verify = |digest: &[u8; 48], body: &[u8]| check(&context, digest, point, [0; 2], body);
    assert_eq!(verify(&blank, &body), Err("zero challenge"));
    body[U_BYTES..U_BYTES + 8].copy_from_slice(&Q.to_le_bytes());
    assert_eq!(verify(&blank, &body), Err("noncanonical extension element"));
    body[U_BYTES..U_BYTES + 8].copy_from_slice(&1u64.to_le_bytes());
    assert_eq!(verify(&blank, &body), Err("byte-column digest mismatch"));
    let hash_columns = |b: &[u8]| -> [u8; 48] {
        Sha384::new()
            .chain_update(b"KP/BYTE-COLUMNS/1")
            .chain_update(&b[..U_BYTES])
            .finalize()
            .into()
    };
    let zero_columns = hash_columns(&body);
    body[U_BYTES - 8..U_BYTES].copy_from_slice(&Q.to_le_bytes());
    let digest = hash_columns(&body);
    assert_eq!(verify(&digest, &body), Err("noncanonical column"));
    body[U_BYTES - 8..U_BYTES].fill(0);
    assert_eq!(
        verify(&zero_columns, &body),
        Err("byte-column transcript mismatch")
    );
    body[U_BYTES + 16..].fill(255);
    assert_eq!(
        verify(&zero_columns, &body),
        Err("byte-column transcript mismatch")
    );
}
