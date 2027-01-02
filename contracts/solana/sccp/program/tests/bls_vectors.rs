//! `CommitQC` signature vectors shared with the EVM and TON destinations.
mod common;
use common::{fixture, hex};
use sccp_solana::bls::{self, curve, h2c, host};
use serde_json::Value;

fn g2(v: &Value) -> [u8; 192] {
    curve::g2_decompress(&hex(&v["compressed"]).try_into().unwrap()).unwrap()
}

#[test]
fn hash_to_g2_and_signatures_match_every_certificate() {
    let doc = fixture("finality_v1.json");
    let rows = doc["certificates"].as_array().unwrap();
    assert_eq!(rows.len(), 13);
    for row in rows {
        let m: [u8; 32] = hex(&row["m"]).try_into().unwrap();
        let hint = host::hint(&m).unwrap();
        assert_eq!(
            h2c::hash_to_g2(&m, &hint).unwrap(),
            g2(&row["hash_to_g2_m"]),
            "{}",
            row["label"]
        );
        let apk = curve::g1_decompress(
            &hex(&row["aggregate_public_key"]["compressed"])
                .try_into()
                .unwrap(),
        )
        .unwrap();
        let sig = g2(&row["aggregate_signature"]);
        assert!(bls::verify(&apk, &m, &sig, &hint), "{}", row["label"]);
        let mut other = m;
        other[31] ^= 1;
        assert!(!bls::verify(
            &apk,
            &other,
            &sig,
            &host::hint(&other).unwrap()
        ));
        assert!(!bls::verify(&apk, &other, &sig, &hint));
    }
}

#[test]
fn a_hint_can_fail_but_never_change_the_point() {
    for seed in 0u8..24 {
        let m = [seed; 32];
        let hint = host::hint(&m).unwrap();
        let point = h2c::hash_to_g2(&m, &hint).unwrap();
        // The other square root of either element is the same point.
        for at in [0, 96] {
            let mut flipped = hint;
            let root = bls::fp::Fp2::from_le(&hint[at..at + 96]).unwrap().neg();
            root.write_le(&mut flipped[at..at + 96]);
            assert_eq!(h2c::hash_to_g2(&m, &flipped), Some(point));
        }
        for at in (0..h2c::HINT_LEN).step_by(37) {
            let mut bad = hint;
            bad[at] ^= 1;
            assert_eq!(h2c::hash_to_g2(&m, &bad), None, "byte {at}");
        }
        assert_eq!(h2c::hash_to_g2(&m, &[0; h2c::HINT_LEN]), None);
        assert_eq!(h2c::hash_to_g2(&m, &[0xff; h2c::HINT_LEN]), None);
    }
}

#[test]
fn identities_are_refused() {
    let m = [7u8; 32];
    let hint = host::hint(&m).unwrap();
    let point = h2c::hash_to_g2(&m, &hint).unwrap();
    let mut o1 = [0u8; 96];
    o1[47] = 0x40;
    let mut o2 = [0u8; 192];
    o2[95] = 0x40;
    assert!(!bls::verify(&o1, &m, &o2, &hint));
    assert!(!bls::verify(&o1, &m, &point, &hint));
    assert!(!bls::verify(&bls::constants::NEG_G1_LE, &m, &o2, &hint));
    assert!(!bls::verify(&[0; 96], &m, &[0; 192], &hint));
}
