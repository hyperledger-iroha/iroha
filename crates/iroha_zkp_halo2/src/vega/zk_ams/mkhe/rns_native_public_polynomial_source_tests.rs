//! Candidate-key and authenticated-opening checks for the native40 publisher.

use super::super::super::{
    rns_native_profile::{
        ZK_AMS_MKHE_RNS_NATIVE_LIMBS_V1 as LIMBS, candidate_profile_v1,
        zk_ams_mkhe_rns_native_profile_v1, zk_ams_mkhe_rns_native_release_candidate_digest_v1,
        zk_ams_mkhe_rns_native_topology_v1,
    },
    rns_native_source::{
        ZkAmsMkheRnsNativeSourceErrorV1 as SourceError, ZkAmsMkheRnsNativeSourceSnapshotV1,
    },
};
use super::super::tests::{FixtureCasFaultV1, FixtureCasV1};
use super::*;

struct Chunk(Arena, Vec<u8>);

impl ZkAmsMkheRnsNativeSecretChunkV1 for Chunk {
    fn arena(&self) -> Arena {
        self.0
    }
    fn as_slice(&self) -> &[u8] {
        &self.1
    }
    fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.1
    }
}

struct Snapshot {
    layout: ZkAmsMkheRnsNativeSourceLayoutV1,
    main: [u8; 32],
    drift: bool,
    fault: Option<SourceComponentV1>,
}

impl Snapshot {
    fn new() -> Self {
        let layout = ZkAmsMkheRnsNativeSourceLayoutV1::new(
            zk_ams_mkhe_rns_native_profile_v1().unwrap().profile_digest,
            zk_ams_mkhe_rns_native_topology_v1()
                .unwrap()
                .topology_digest,
            zk_ams_mkhe_rns_native_release_candidate_digest_v1().unwrap(),
            [0x31; 32],
            [0x32; 32],
        )
        .unwrap();
        Self {
            layout,
            main: [0x41; 32],
            drift: false,
            fault: None,
        }
    }
}

impl ZkAmsMkheRnsNativeSourceSnapshotV1 for Snapshot {
    type Chunk = Chunk;
    fn layout(&self) -> ZkAmsMkheRnsNativeSourceLayoutV1 {
        self.layout
    }
    fn snapshot_digest(&self, arena: Arena) -> [u8; 32] {
        match arena {
            Arena::Main => self.main,
            Arena::Nonce => [0x42; 32],
        }
    }
    fn read_slot(&mut self, arena: Arena, slot: u64) -> Result<Self::Chunk, SourceError> {
        if self.drift {
            self.main[0] ^= 1;
        }
        let mut bytes = vec![0; arena.plaintext_bytes() as usize];
        if arena == Arena::Nonce {
            bytes[0] = slot as u8 + 1;
        } else {
            for record in [0, 42] {
                for (component, scalar) in [
                    (SourceComponentV1::CanonicalPlaintext, 11_i64),
                    (SourceComponentV1::Ephemeral, 1),
                    (SourceComponentV1::ErrorZero, -1),
                    (SourceComponentV1::ErrorOne, 2),
                ] {
                    if slot != absolute_main_slot_v1(record, component, 0).unwrap() {
                        continue;
                    }
                    let invalid = self.fault == Some(component);
                    if component == SourceComponentV1::CanonicalPlaintext {
                        bytes[..32].fill(if invalid { 255 } else { 0 });
                        bytes[31] = scalar as u8 + record as u8;
                    } else {
                        let value = if invalid { 3 } else { scalar };
                        bytes[..8].copy_from_slice(&value.to_be_bytes());
                    }
                }
            }
        }
        Ok(Chunk(arena, bytes))
    }
}

impl ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1 for Snapshot {}

fn polynomials(profile: &BgvProfile) -> (RnsPolynomial, RnsPolynomial) {
    let mut a = RnsPolynomial::zero(profile);
    let mut b = RnsPolynomial::zero(profile);
    for limb in 0..LIMBS {
        a.coefficients[limb * DEGREE] = 5 + limb as u64;
        b.coefficients[limb * DEGREE] = 7 + limb as u64;
    }
    (a, b)
}

#[test]
fn native_key_rejects_short_or_noncanonical_polynomials_before_publication() {
    let receipt = Snapshot::new().structural_receipt().unwrap();
    let profile = candidate_profile_v1();
    for truncate in [true, false] {
        let (mut a, b) = polynomials(&profile);
        if truncate {
            a.coefficients.truncate((LIMBS - 1) * DEGREE);
        } else {
            *a.coefficients.last_mut().unwrap() = profile.moduli[LIMBS - 1];
        }
        assert!(matches!(
            RnsNativePublicationKeyV1::new_v1(&profile, 1, [0x21; 32], a, b, receipt, [1; 32]),
            Err(Error::InvalidSource)
        ));
    }
}

#[test]
fn native_key_and_both_ciphertext_roles_use_all_limbs_of_the_same_opening() {
    let mut snapshot = Snapshot::new();
    let receipt = snapshot.structural_receipt().unwrap();
    let profile = candidate_profile_v1();
    let (a, b) = polynomials(&profile);
    let mut hash = Keccak256::new();
    hash.update(OWNER_DOMAIN);
    hash.update(&profile.digest().unwrap());
    hash.update(&1_u64.to_be_bytes());
    hash.update(&[0x21; 32]);
    hash.update(&receipt.receipt_digest);
    for polynomial in [&a, &b] {
        hash_rns_polynomial(&mut hash, polynomial, &profile).unwrap();
    }
    let key =
        RnsNativePublicationKeyV1::new_v1(&profile, 1, [0x21; 32], a, b, receipt, hash.finalize())
            .unwrap();
    assert_eq!(key.epoch(), 1);
    assert_eq!(key.receipt(), receipt);
    assert_eq!(key.roster_digest(), [0x21; 32]);
    let mut source = NativeCoefficients::begin(key, &mut snapshot).unwrap();
    let mut values = [0; COEFFICIENTS_PER_CHUNK_V1];
    for ordinal in 0..2 * LIMBS {
        let position = RnsNativePublicPolynomialPositionV1::from_ordinal_v1(ordinal).unwrap();
        for chunk in 0..CHUNKS_PER_OBJECT_V1 {
            let request = RnsNativePublicPolynomialChunkRequestV1::new_v1(position, chunk).unwrap();
            source.fill_next_chunk_v1(request, &mut values).unwrap();
            let expected = if ordinal < LIMBS { 5 } else { 7 } + (ordinal % LIMBS) as u64;
            assert_eq!(values[0], if chunk == 0 { expected } else { 0 });
            assert!(values[1..].iter().all(|value| *value == 0));
        }
    }
    // Exercise the original and final record of each component without a
    // multi-gigabyte CAS. The single cursor only permits exact next requests.
    for (role, record, start) in [
        (Role::CiphertextC0, 0_usize, 2 * LIMBS),
        (Role::CiphertextC0, 42, 44 * LIMBS),
        (Role::CiphertextC1, 0, 45 * LIMBS),
        (Role::CiphertextC1, 42, 87 * LIMBS),
    ] {
        for limb in [0, LIMBS - 1] {
            let position =
                RnsNativePublicPolynomialPositionV1::from_ordinal_v1(start + limb).unwrap();
            assert_eq!(position.role, role);
            assert_eq!(position.record, Some(record as u8));
            source.encrypt_limb(position).unwrap();
            let modulus = profile.moduli[limb];
            let t = bytes_mod_u64(&VEGA_T256_SCALAR_MODULUS_BE_V1, modulus);
            let constant = if role == Role::CiphertextC0 {
                7 + limb as u64 + 11 + record as u64 + modulus - t
            } else {
                5 + limb as u64 + 2 * t
            };
            assert_eq!(source.product[0], constant % modulus);
            assert!(source.product[1..].iter().all(|value| *value == 0));
        }
    }
    let wrong = RnsNativePublicPolynomialPositionV1::from_ordinal_v1(2 * LIMBS + 1).unwrap();
    let request = RnsNativePublicPolynomialChunkRequestV1::new_v1(wrong, 0).unwrap();
    assert_eq!(
        source.fill_next_chunk_v1(request, &mut values),
        Err(Error::InvalidOrder)
    );
    assert_eq!(source.source_identity_v1(), Err(Error::InvalidSource));
    let key = source.key;
    let mut source = NativeCoefficients::begin(key, &mut snapshot).unwrap();
    for component in [
        SourceComponentV1::CanonicalPlaintext,
        SourceComponentV1::Ephemeral,
        SourceComponentV1::ErrorOne,
    ] {
        source.snapshot.fault = Some(component);
        assert_eq!(
            source.read_component(0, component),
            Err(Error::InvalidCoefficient)
        );
    }
    source.snapshot.fault = None;
    source.snapshot.drift = true;
    assert_eq!(
        source.read_component(0, SourceComponentV1::Ephemeral),
        Err(Error::InvalidSource)
    );
    let key = source.key;
    assert!(matches!(
        publish_rns_native_openings_v1(
            key,
            &mut snapshot,
            FixtureCasV1::new_v1(FixtureCasFaultV1::BeginPanic)
        ),
        Err(Error::InvalidSource)
    ));
}
