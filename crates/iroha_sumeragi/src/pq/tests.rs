//! Tests of the ML-DSA half of the hybrid suite: wire layouts, roster alignment, the
//! position-bound list checks, formation order and digest framing. The named tests of the
//! `MQ1`–`MQ6` mutations (spec §13.4) are here.

use super::{fake::*, *};
use crate::{
    message::VoteKind,
    preimage,
    testing::{FakeCrypto, FakeValidators, TEST_EPOCH},
    types::{Bitmap, Hash32},
};

const I: Hash32 = Hash32([0x11; 32]);

fn h(byte: u8) -> Hash32 {
    Hash32([byte; 32])
}

/// A fake committee with its fake ML-DSA roster.
struct World {
    validators: FakeValidators,
    roster: PqRoster,
}

impl World {
    fn new(n: usize) -> Self {
        let validators = FakeValidators::new(n, 7, None);
        let roster = fake_roster(&validators.committee).expect("fake roster");
        Self { validators, roster }
    }

    fn verifier(&self) -> PqVerifier<'_> {
        PqVerifier::new(&FakePqCrypto, &self.roster)
    }

    fn pq(&self, seat: ValidatorIndex, msg: &[u8]) -> PqSignature {
        FakePqSigner::for_member(&self.validators.key(seat))
            .pq_sign(msg)
            .expect("fake ML-DSA signing succeeds")
    }

    fn commit_qc(&self, signers: &[ValidatorIndex]) -> Qc {
        self.validators
            .qc(VoteKind::Commit, &I, 5, 1, &h(2), &h(3), signers)
    }

    /// The list of `qc` signed by `seats`, in the given order.
    fn qc_list(&self, qc: &Qc, seats: &[ValidatorIndex]) -> PqSignatures {
        let msg = qc.preimage();
        PqSignatures::new(seats.iter().map(|seat| self.pq(*seat, &msg)).collect())
    }

    /// The list of `tc` with entry `j` signed by `seats[j]` over `hqs[j]`.
    fn tc_list(
        &self,
        tc: &TimeoutCert,
        seats: &[ValidatorIndex],
        hqs: &[Option<u64>],
    ) -> PqSignatures {
        PqSignatures::new(
            seats
                .iter()
                .zip(hqs)
                .map(|(seat, hq)| {
                    let msg =
                        preimage::tmo_preimage(&tc.instance, &tc.epoch, tc.height, tc.view, *hq);
                    self.pq(*seat, &msg)
                })
                .collect(),
        )
    }
}

/// The timeout preimage of every `hq` signed by `tc`'s entries.
fn tc_preimages(tc: &TimeoutCert) -> BTreeMap<Option<u64>, Vec<u8>> {
    tc.entries
        .iter()
        .map(|entry| {
            let msg = preimage::tmo_preimage(&tc.instance, &tc.epoch, tc.height, tc.view, entry.hq);
            (entry.hq, msg)
        })
        .collect()
}

fn quorum_prefix(n: usize) -> Vec<ValidatorIndex> {
    (0..index_of(crate::types::quorum(n))).collect()
}

#[test]
fn pq_values_have_fixed_layouts_and_round_trip() {
    use norito::codec::{DecodeAll, Encode as _};

    let key = fake_pq_key(&World::new(4).validators.key(0));
    let signature = fake_pq_sig(&key, b"preimage");
    let bytes = signature.encode();
    let back = PqSignature::decode_all(&mut bytes.as_slice()).expect("decode signature");
    assert_eq!(back, signature);
    assert!(
        PqSignature::decode_all(&mut &bytes[..bytes.len() - 1]).is_err(),
        "a truncated signature does not decode"
    );
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(
        PqSignature::decode_all(&mut longer.as_slice()).is_err(),
        "a signature with a trailing byte does not decode"
    );

    let list = PqSignatures::new(vec![signature.clone(), fake_pq_sig(&key, b"other")]);
    let bytes = list.encode();
    let back = PqSignatures::decode_all(&mut bytes.as_slice()).expect("decode list");
    assert_eq!(back, list);
    assert_eq!(back.len(), 2);
    assert!(!back.is_empty() && PqSignatures::default().is_empty());

    let bytes = key.encode();
    let back = PqPublicKey::decode_all(&mut bytes.as_slice()).expect("decode key");
    assert_eq!(back, key);
    assert!(PqPublicKey::new(Vec::new()).is_err());
    assert!(PqPublicKey::new(vec![1; MAX_PQ_PUBLIC_KEY_LEN + 1]).is_err());
    let largest = PqPublicKey::new(vec![1; MAX_PQ_PUBLIC_KEY_LEN]).expect("ML-DSA-65 key length");
    assert_eq!(largest.as_bytes().len(), 1952);
    assert!(!PqPublicKey::unchecked(Vec::new()).is_well_formed());

    for suite in [SignatureSuite::Bls, SignatureSuite::HybridMlDsa65] {
        let bytes = suite.encode();
        let back = SignatureSuite::decode_all(&mut bytes.as_slice()).expect("decode suite");
        assert_eq!(back, suite);
    }
    assert!(
        SignatureSuite::decode_all(&mut 2u32.to_le_bytes().as_slice()).is_err(),
        "an unknown suite does not decode"
    );
    assert!(!SignatureSuite::Bls.requires_pq());
    assert!(SignatureSuite::HybridMlDsa65.requires_pq());
    assert!(format!("{signature:?}").starts_with("pqsig:"));
    assert!(format!("{key:?}").starts_with("pqpk:"));
}

#[test]
fn fake_pq_scheme_is_deterministic_and_binds_key_and_message() {
    let world = World::new(4);
    let signer = FakePqSigner::for_member(&world.validators.key(1));
    assert_eq!(
        *signer.pq_public_key(),
        fake_pq_key(&world.validators.key(1))
    );
    assert_eq!(world.roster.get(1), Some(signer.pq_public_key()));
    let first = signer.pq_sign(b"m").expect("sign");
    assert_eq!(signer.pq_sign(b"m").expect("sign"), first, "deterministic");
    assert_ne!(
        signer.pq_sign(b"n").expect("sign"),
        first,
        "binds the message"
    );
    assert_ne!(world.pq(2, b"m"), first, "binds the key");
    let key = signer.pq_public_key();
    assert!(FakePqCrypto.verify_pq(key, b"m", &first));
    assert!(!FakePqCrypto.verify_pq(key, b"n", &first));
    let mut tampered = first.clone();
    tampered.0[PQ_SIGNATURE_LEN - 1] ^= 1;
    assert!(!FakePqCrypto.verify_pq(key, b"m", &tampered));
    assert!(!FakePqCrypto.verify_pq(&PqPublicKey::unchecked(Vec::new()), b"m", &first));
}

#[test]
fn pq_roster_aligns_one_well_formed_key_to_each_seat() {
    let world = World::new(4);
    let committee = &world.validators.committee;
    let keys: Vec<PqPublicKey> = committee.members().iter().map(fake_pq_key).collect();
    assert_eq!(world.roster.keys(), keys.as_slice());
    assert_eq!(world.roster.n(), 4);
    assert_eq!(world.roster.get(3), Some(&keys[3]));
    assert_eq!(world.roster.get(4), None);

    let short = PqRoster::new(committee, keys[..3].to_vec());
    assert_eq!(
        short,
        Err(PqRosterError::LengthMismatch {
            members: 4,
            keys: 3
        })
    );
    let mut malformed = keys.clone();
    malformed[2] = PqPublicKey::unchecked(Vec::new());
    assert_eq!(
        PqRoster::new(committee, malformed),
        Err(PqRosterError::MalformedKey { seat: 2 })
    );

    assert!(fake_roster(&World::new(31).validators.committee).is_ok());
    let large = FakeValidators::new(32, 7, None);
    assert_eq!(
        fake_roster(&large.committee),
        Err(PqRosterError::CommitteeTooLarge { n: 32 })
    );

    let messages = [
        (
            PqRosterError::CommitteeTooLarge { n: 32 },
            "hybrid committee of 32 members exceeds 31",
        ),
        (
            PqRosterError::LengthMismatch {
                members: 4,
                keys: 3,
            },
            "3 ML-DSA keys for 4 members",
        ),
        (
            PqRosterError::MalformedKey { seat: 2 },
            "malformed ML-DSA key at seat 2",
        ),
        (
            PqRosterError::SharedKey {
                first: 1,
                second: 3,
            },
            "seats 1 and 3 share one ML-DSA key",
        ),
    ];
    for (error, message) in messages {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn pq_roster_refuses_a_key_shared_by_two_seats() {
    let world = World::new(4);
    let committee = &world.validators.committee;
    let mut keys: Vec<PqPublicKey> = committee.members().iter().map(fake_pq_key).collect();
    keys[3] = keys[1].clone();
    assert_eq!(
        PqRoster::new(committee, keys),
        Err(PqRosterError::SharedKey {
            first: 1,
            second: 3
        }),
        "a roster must refuse an ML-DSA key shared by two seats"
    );
}

#[test]
fn pq_qc_list_verifies_each_signer_in_ascending_seat_order() {
    for n in [1usize, 4, 7, 31] {
        let world = World::new(n);
        let q = crate::types::quorum(n);
        let prefix = quorum_prefix(n);
        let suffix: Vec<ValidatorIndex> = (index_of(n - q)..index_of(n)).collect();
        for signers in [prefix, suffix] {
            let qc = world.commit_qc(&signers);
            let list = world.qc_list(&qc, &signers);
            assert_eq!(world.verifier().verify_qc_list(&qc, &list), Ok(()), "n={n}");
        }
    }
    let world = World::new(7);
    let spread = [0, 1, 2, 4, 6];
    let qc = world.commit_qc(&spread);
    let list = world.qc_list(&qc, &spread);
    assert_eq!(world.verifier().verify_qc_list(&qc, &list), Ok(()));

    let msg = qc.preimage();
    let verifier = world.verifier();
    assert_eq!(verifier.verify_one(4, &msg, &world.pq(4, &msg)), Ok(()));
    assert_eq!(
        verifier.verify_one(3, &msg, &world.pq(4, &msg)),
        Err(PqCertError::BadSignature { position: 0 })
    );
    assert_eq!(
        verifier.verify_one(7, &msg, &world.pq(4, &msg)),
        Err(PqCertError::SignerOutOfRange)
    );
}

#[test]
fn pq_qc_list_refuses_a_malformed_bitmap() {
    let world = World::new(4);
    let signers = quorum_prefix(4);
    let mut qc = world.commit_qc(&signers);
    let list = world.qc_list(&qc, &signers);
    qc.signers = Bitmap::from_bytes(vec![0b0111, 0]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &list),
        Err(PqCertError::MalformedBitmap)
    );
    qc.signers = Bitmap::from_bytes(vec![0b1_0011]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &list),
        Err(PqCertError::MalformedBitmap)
    );
}

#[test]
fn pq_list_must_hold_exactly_one_signature_per_signer() {
    let world = World::new(4);
    let signers = [0, 1, 2];
    let qc = world.commit_qc(&signers);
    assert_eq!(
        world
            .verifier()
            .verify_qc_list(&qc, &world.qc_list(&qc, &signers)),
        Ok(())
    );
    let superset = world.qc_list(&qc, &[0, 1, 2, 3]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &superset),
        Err(PqCertError::ListLength {
            signers: 3,
            signatures: 4
        }),
        "a certificate's ML-DSA list must hold exactly one signature per signer"
    );
    let repeated = world.qc_list(&qc, &[0, 1, 2, 2]);
    assert!(world.verifier().verify_qc_list(&qc, &repeated).is_err());
    let short = world.qc_list(&qc, &[0, 1]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &short),
        Err(PqCertError::ListLength {
            signers: 3,
            signatures: 2
        })
    );
}

#[test]
fn pq_absent_list_is_refused_under_the_hybrid_suite() {
    let world = World::new(4);
    let qc = world.commit_qc(&[0, 1, 2]);
    assert_eq!(
        world
            .verifier()
            .verify_qc_list(&qc, &PqSignatures::default()),
        Err(PqCertError::ListLength {
            signers: 3,
            signatures: 0
        }),
        "an absent ML-DSA list must be refused under the hybrid suite"
    );
    let tc = world
        .validators
        .tc(&I, 5, 2, &[(0, None), (1, None), (2, None)]);
    assert_eq!(
        world
            .verifier()
            .verify_tc_list(&tc, &tc_preimages(&tc), &PqSignatures::default()),
        Err(PqCertError::ListLength {
            signers: 3,
            signatures: 0
        })
    );
}

#[test]
fn pq_list_is_bound_to_signer_positions() {
    let world = World::new(4);
    let signers = [0, 1, 2];
    let qc = world.commit_qc(&signers);
    let swapped = world.qc_list(&qc, &[1, 0, 2]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &swapped),
        Err(PqCertError::BadSignature { position: 0 }),
        "each ML-DSA signature must verify at its own signer position"
    );
    let duplicated = world.qc_list(&qc, &[0, 0, 2]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &duplicated),
        Err(PqCertError::BadSignature { position: 1 })
    );
}

#[test]
fn pq_list_uses_each_signers_own_seat_key() {
    let world = World::new(4);
    let signers = [1, 2, 3];
    let qc = world.commit_qc(&signers);
    let positional = world.qc_list(&qc, &[0, 1, 2]);
    assert_eq!(
        world.verifier().verify_qc_list(&qc, &positional),
        Err(PqCertError::BadSignature { position: 0 }),
        "each ML-DSA signature must verify under its signer's seat key"
    );
    let genuine = world.qc_list(&qc, &signers);
    assert_eq!(world.verifier().verify_qc_list(&qc, &genuine), Ok(()));
}

#[test]
fn pq_tc_list_checks_each_entry_over_its_own_hq() {
    let world = World::new(4);
    let low = world
        .validators
        .qc(VoteKind::Prepare, &I, 5, 1, &h(2), &h(3), &[0, 1, 2]);
    let high = world
        .validators
        .qc(VoteKind::Prepare, &I, 5, 2, &h(4), &h(5), &[1, 2, 3]);
    let tc = world
        .validators
        .tc(&I, 5, 3, &[(0, Some(low)), (1, None), (3, Some(high))]);
    assert_eq!(tc.epoch, TEST_EPOCH.id);
    let seats = [0, 1, 3];
    let hqs = [Some(1), None, Some(2)];
    let preimages = tc_preimages(&tc);
    assert_eq!(preimages.len(), 3);
    let genuine = world.tc_list(&tc, &seats, &hqs);
    assert_eq!(
        world.verifier().verify_tc_list(&tc, &preimages, &genuine),
        Ok(())
    );

    let over_max = world.tc_list(&tc, &seats, &[Some(2), Some(2), Some(2)]);
    assert_eq!(
        world.verifier().verify_tc_list(&tc, &preimages, &over_max),
        Err(PqCertError::BadSignature { position: 0 })
    );
    let swapped = world.tc_list(&tc, &[1, 0, 3], &hqs);
    assert_eq!(
        world.verifier().verify_tc_list(&tc, &preimages, &swapped),
        Err(PqCertError::BadSignature { position: 0 })
    );
    let superset = PqSignatures::new(
        genuine
            .as_slice()
            .iter()
            .cloned()
            .chain([world.pq(2, b"extra")])
            .collect(),
    );
    assert_eq!(
        world.verifier().verify_tc_list(&tc, &preimages, &superset),
        Err(PqCertError::ListLength {
            signers: 3,
            signatures: 4
        })
    );
    let mut partial = preimages.clone();
    partial.remove(&None);
    assert_eq!(
        world.verifier().verify_tc_list(&tc, &partial, &genuine),
        Err(PqCertError::MissingPreimage { position: 1 })
    );
    let mut foreign = tc.clone();
    foreign.entries[2].signer = 4;
    assert_eq!(
        world
            .verifier()
            .verify_tc_list(&foreign, &preimages, &genuine),
        Err(PqCertError::SignerOutOfRange)
    );
}

#[test]
fn pq_digest_suffix_binds_every_signature() {
    let world = World::new(4);
    let signers = [0, 1, 2];
    let qc = world.commit_qc(&signers);
    let genuine = world.qc_list(&qc, &signers);
    let mut other = genuine.as_slice().to_vec();
    other[2] = world.pq(2, b"another message");
    let other = PqSignatures::new(other);
    let mut a = Vec::new();
    genuine.put_digest_suffix(&mut a);
    let mut b = Vec::new();
    other.put_digest_suffix(&mut b);
    assert_ne!(
        a, b,
        "the certificate digest must bind every ML-DSA signature"
    );

    assert_eq!(a.len(), 4 + 3 * PQ_SIGNATURE_LEN);
    assert_eq!(a[..4], 3u32.to_be_bytes());
    for (position, signature) in genuine.as_slice().iter().enumerate() {
        let start = 4 + position * PQ_SIGNATURE_LEN;
        assert_eq!(a[start..start + PQ_SIGNATURE_LEN], signature.0);
    }
    let mut empty = Vec::new();
    PqSignatures::default().put_digest_suffix(&mut empty);
    assert_eq!(empty, 0u32.to_be_bytes());

    let crypto = FakeCrypto::new();
    let digest = |list: &PqSignatures| {
        let mut out = preimage::qc_digest_preimage(&qc);
        list.put_digest_suffix(&mut out);
        crate::crypto::Crypto::hash(&crypto, &out)
    };
    assert_ne!(digest(&genuine), digest(&other));
    assert_ne!(digest(&genuine), qc.digest(&crypto));
}

#[test]
fn pq_formation_takes_signatures_in_strictly_ascending_signer_order() {
    let world = World::new(7);
    let signers = [0, 2, 3, 5, 6];
    let qc = world.commit_qc(&signers);
    let msg = qc.preimage();
    let signatures: Vec<PqSignature> = signers.iter().map(|seat| world.pq(*seat, &msg)).collect();
    let entries: Vec<(ValidatorIndex, &PqSignature)> =
        signers.iter().copied().zip(signatures.iter()).collect();
    let formed = PqSignatures::from_signer_order(&entries).expect("ascending signers");
    assert_eq!(formed.as_slice(), signatures.as_slice());
    assert_eq!(world.verifier().verify_qc_list(&qc, &formed), Ok(()));

    let mut descending = entries.clone();
    descending.swap(0, 1);
    assert_eq!(
        PqSignatures::from_signer_order(&descending),
        Err(FormError::BadSigner)
    );
    let mut repeated = entries.clone();
    repeated[1] = repeated[0];
    assert_eq!(
        PqSignatures::from_signer_order(&repeated),
        Err(FormError::BadSigner)
    );
    assert_eq!(
        PqSignatures::from_signer_order(&[]),
        Ok(PqSignatures::default())
    );
}
