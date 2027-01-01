//! Tests of the ML-DSA half of the hybrid suite: wire layouts, roster alignment, the
//! position-bound list checks, formation order and digest framing. The named tests of the
//! `MQ1`–`MQ9` mutations (spec §13.4) are here.

use super::{fake::*, *};
use crate::{
    message::VoteKind,
    preimage,
    testing::{FakeCrypto, FakeValidators, TEST_EPOCH},
    types::{Bitmap, Hash32},
};

impl PqCrypto for FakeCrypto {
    fn verify_pq(&self, key: &PqPublicKey, msg: &[u8], sig: &PqSignature) -> bool {
        FakePqCrypto.verify_pq(key, msg, sig)
    }
}

impl HybridCrypto for FakeCrypto {
    fn admitted_keys(&self, _: &crate::types::PublicKey, key: &PqPublicKey) -> bool {
        key.is_well_formed()
    }
}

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

#[test]
fn hybrid_refuses_a_detached_mldsa_committee_as_the_bls_half() {
    use crate::types::{Committee, HeightConfig, PublicKey};
    let keys = (0u8..4)
        .map(|byte| PublicKey::new(vec![byte; iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES]).unwrap())
        .collect();
    let config = HeightConfig {
        epoch: Box::new(TEST_EPOCH),
        committee: Committee::new(keys).unwrap(),
        params: Default::default(),
    };
    let roster = fake_roster(&config.committee).unwrap();
    assert!(matches!(
        HybridVerifier::new(
            &FakeCrypto::new(),
            &I,
            5,
            &config,
            SignatureSuite::HybridMlDsa65,
            roster.keys().to_vec(),
        ),
        Err(HybridError::Admission)
    ));
}

#[test]
fn hybrid_qc_requires_both_halves_at_the_authenticated_height() {
    use crate::{crypto::CertError, types::HeightConfig};
    let crypto = FakeCrypto::new();
    for f in 1..=10 {
        let n = 3 * f + 1;
        let world = World::new(n);
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: world.validators.committee.clone(),
            params: Default::default(),
        };
        let make =
            |suite, height, keys| HybridVerifier::new(&crypto, &I, height, &config, suite, keys);
        let keys = world.roster.keys().to_vec();
        assert!(make(SignatureSuite::Bls, 5, keys.clone()).is_err());
        assert!(make(SignatureSuite::HybridMlDsa65, 0, keys.clone()).is_err());
        let verifier = make(SignatureSuite::HybridMlDsa65, 5, keys.clone()).unwrap();
        let seats: Vec<_> = (index_of(f)..index_of(n)).collect();
        let qc = world.commit_qc(&seats);
        let list = world.qc_list(&qc, &seats);
        let digest = verifier.verify_qc(&qc, &list).unwrap();
        let checked = verifier.verify_commit(&qc, &list).unwrap();
        assert_eq!(checked.native_digest(), digest);
        assert!(std::ptr::eq(checked.sccp_qc(), &qc));
        let (message, mask) = checked.attestation_input();
        assert_eq!(message, qc.preimage());
        assert_eq!(message.len(), 165);
        assert_eq!(mask, seats.iter().fold(0, |m, i| m | (1u32 << i)));
        assert!(
            verifier
                .verify_commit(&qc, &PqSignatures::default())
                .is_err()
        );
        let mut wrong_bls = qc.clone();
        wrong_bls.agg_sig.0[0] ^= 1;
        assert!(verifier.verify_commit(&wrong_bls, &list).is_err());
        let prepare = world
            .validators
            .qc(VoteKind::Prepare, &I, 5, 1, &h(2), &h(3), &seats);
        let prepare_list = world.qc_list(&prepare, &seats);
        assert!(verifier.verify_qc(&prepare, &prepare_list).is_ok());
        assert!(matches!(
            verifier.verify_commit(&prepare, &prepare_list),
            Err(HybridError::NotCommit)
        ));
        let mut frame = preimage::qc_digest_preimage(&qc);
        list.put_digest_suffix(&mut frame);
        assert_eq!(digest, crate::crypto::Crypto::hash(&crypto, &frame));
        let mut bad = list.clone();
        bad.0[0].0[0] ^= 1;
        assert!(
            verifier.verify_qc(&qc, &bad).is_err(),
            "hybrid QC must reject a valid BLS aggregate with a corrupted ML-DSA half"
        );
        assert!(verifier.verify_qc(&qc, &PqSignatures::default()).is_err());
        let mut wrong = qc.clone();
        wrong.agg_sig.0[0] ^= 1;
        assert_eq!(
            verifier.verify_qc(&wrong, &list),
            Err(HybridError::Bls(CertError::BadSignature))
        );
        let other_height = make(SignatureSuite::HybridMlDsa65, 6, keys.clone()).unwrap();
        assert_eq!(other_height.verify_qc(&qc, &list), Err(HybridError::Height));
        let mut stale = keys;
        stale.swap(0, f);
        assert!(
            make(SignatureSuite::HybridMlDsa65, 5, stale)
                .unwrap()
                .verify_qc(&qc, &list)
                .is_err()
        );
        let over: Vec<_> = (index_of(f - 1)..index_of(n)).collect();
        let over_qc = world.commit_qc(&over);
        assert_eq!(
            verifier.verify_qc(&over_qc, &world.qc_list(&over_qc, &over)),
            Err(HybridError::Bls(CertError::TooManySigners))
        );
    }
}

#[test]
fn hybrid_prepares_form_in_seat_order_and_timeouts_require_the_high_list() {
    use crate::types::HeightConfig;
    let crypto = FakeCrypto::new();
    let world = World::new(4);
    let config = HeightConfig {
        epoch: Box::new(TEST_EPOCH),
        committee: world.validators.committee.clone(),
        params: Default::default(),
    };
    let verifier = HybridVerifier::new(
        &crypto,
        &I,
        5,
        &config,
        SignatureSuite::HybridMlDsa65,
        world.roster.keys().to_vec(),
    )
    .unwrap();
    let votes = [3, 0, 2].map(|seat| {
        let vote = world
            .validators
            .vote(VoteKind::Prepare, seat, &I, 5, 1, &h(2), &h(3));
        let sig = world.pq(seat, &vote.preimage());
        (vote, sig)
    });
    let refs = votes.each_ref().map(|(vote, sig)| (vote, sig));
    let (qc, list) = verifier.form_qc(&refs).unwrap();
    assert_eq!(list, world.qc_list(&qc, &[0, 2, 3]));
    assert!(verifier.verify_qc(&qc, &list).is_ok());
    assert!(verifier.form_qc(&refs[..2]).is_err());
    let mut bad = refs;
    bad[0].1 = refs[1].1;
    assert!(verifier.form_qc(&bad).is_err());
    let timeout = world.validators.timeout(1, &I, 5, 3, Some(qc));
    let signed = world.pq(1, &timeout.preimage());
    assert!(
        verifier
            .verify_timeout(&timeout, &signed, Some(&list))
            .is_ok()
    );
    assert!(verifier.verify_timeout(&timeout, &signed, None).is_err());
    let mut damaged = list.clone();
    damaged.0[1].0[0] ^= 1;
    assert!(
        verifier
            .verify_timeout(&timeout, &signed, Some(&damaged))
            .is_err()
    );
    assert!(
        verifier
            .verify_timeout(&timeout, &world.pq(0, &timeout.preimage()), Some(&list))
            .is_err()
    );
    let empty = world.validators.timeout(1, &I, 5, 3, None);
    let signed = world.pq(1, &empty.preimage());
    assert!(verifier.verify_timeout(&empty, &signed, None).is_ok());
    assert!(
        verifier
            .verify_timeout(&empty, &signed, Some(&list))
            .is_err()
    );

    let later = world.validators.timeout(3, &I, 5, 3, None);
    let signed_later = world.pq(3, &later.preimage());
    let middle = world.validators.timeout(2, &I, 5, 3, None);
    let signed_middle = world.pq(2, &middle.preimage());
    let signed_high = world.pq(1, &timeout.preimage());
    let timeouts = [
        (&later, &signed_later, None),
        (&timeout, &signed_high, Some(&list)),
        (&middle, &signed_middle, None),
    ];
    let (tc, timeout_list, high) = verifier.form_tc(&timeouts).unwrap();
    assert_eq!(high.as_ref(), Some(&list));
    assert_eq!(tc.high_pqc, timeout.high_pqc);
    let bls = crate::crypto::Verifier::new(&crypto, &I, &config.epoch.id, &config.committee);
    assert!(bls.verify_tc(&tc).is_ok());
    assert!(
        world
            .verifier()
            .verify_tc_list(&tc, &tc_preimages(&tc), &timeout_list)
            .is_ok()
    );
    let mut extra = timeouts.to_vec();
    extra.push((&empty, &signed, None));
    assert_eq!(
        verifier.form_tc(&extra),
        Err(HybridError::Formation(FormError::TooMany))
    );
    let mut missing = timeouts;
    missing[1].2 = None;
    assert_eq!(
        verifier.form_tc(&missing),
        Err(HybridError::HighListPresence)
    );
}

#[test]
fn hybrid_tc_receipt_binds_nested_digest_and_each_signers_exact_timeout() {
    use crate::{
        crypto::{CertError, Crypto},
        types::HeightConfig,
    };
    let crypto = FakeCrypto::new();
    for f in 1..=10 {
        let n = 3 * f + 1;
        let world = World::new(n);
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: world.validators.committee.clone(),
            params: Default::default(),
        };
        let verifier = HybridVerifier::new(
            &crypto,
            &I,
            5,
            &config,
            SignatureSuite::HybridMlDsa65,
            world.roster.keys().to_vec(),
        )
        .unwrap();
        // Use a nonzero first seat and three preimages. The maximum hq comes
        // first in seat order, so the BLS group order differs from list order.
        let seats: Vec<_> = (index_of(f)..index_of(n)).collect();
        let prepare = |view| {
            world
                .validators
                .qc(VoteKind::Prepare, &I, 5, view, &h(2), &h(3), &seats)
        };
        let high = prepare(4);
        let lower = prepare(2);
        let nested = world.qc_list(&high, &seats);
        let entries = seats
            .iter()
            .enumerate()
            .map(|(i, &seat)| {
                (
                    seat,
                    match i % 3 {
                        0 => Some(high.clone()),
                        1 => None,
                        _ => Some(lower.clone()),
                    },
                )
            })
            .collect::<Vec<_>>();
        let tc = world.validators.tc(&I, 5, 7, &entries);
        let hqs = tc.entries.iter().map(|entry| entry.hq).collect::<Vec<_>>();
        let list = world.tc_list(&tc, &seats, &hqs);
        let digest = verifier.verify_tc(&tc, &list, Some(&nested)).unwrap();
        // External SHA-256 replay of both fake schemes and the §4.5 layout.
        let golden = match n {
            4 => Some("40e2660fd3263a25da2751723f8f52d2caad28525cb2b8cfa4a3b0f862dfa214"),
            31 => Some("b9eb5be0449a5338e5ef6ffd8bacc294a7b9dd26050c6e250375053ff67d89ca"),
            _ => None,
        };
        if let Some(expected) = golden {
            assert_eq!(digest.to_string(), expected);
        }
        // Independent §4.5 construction, never using the candidate TC digest.
        let mut qc_frame = preimage::qc_digest_preimage(&high);
        nested.put_digest_suffix(&mut qc_frame);
        let mut frame = preimage::TAG_TC.to_vec();
        frame.extend_from_slice(tc.instance.as_bytes());
        frame.extend_from_slice(&tc.epoch.epoch.to_be_bytes());
        frame.extend_from_slice(tc.epoch.context.as_bytes());
        frame.extend_from_slice(&tc.height.to_be_bytes());
        frame.extend_from_slice(&tc.view.to_be_bytes());
        frame.extend_from_slice(&u32::try_from(tc.entries.len()).unwrap().to_be_bytes());
        for entry in &tc.entries {
            frame.extend_from_slice(&entry.signer.to_be_bytes());
            preimage::enc_view(&mut frame, entry.hq);
        }
        frame.extend_from_slice(
            &u32::try_from(tc.agg_sig.as_bytes().len())
                .unwrap()
                .to_be_bytes(),
        );
        frame.extend_from_slice(tc.agg_sig.as_bytes());
        preimage::opt_digest(&mut frame, Some(&crypto.hash(&qc_frame)));
        list.put_digest_suffix(&mut frame);
        assert_eq!(digest, crypto.hash(&frame));
        let mut classical_high = preimage::tc_digest_preimage(&crypto, &tc);
        list.put_digest_suffix(&mut classical_high);
        assert_ne!(digest, crypto.hash(&classical_high));
        assert_ne!(digest, tc.digest(&crypto));

        let check = |list: &PqSignatures| verifier.verify_tc(&tc, list, Some(&nested));
        let mut wrong_hqs = hqs.clone();
        wrong_hqs.swap(0, 1);
        assert!(check(&world.tc_list(&tc, &seats, &wrong_hqs)).is_err());
        let mut wrong = list.clone();
        wrong.0.swap(0, 1);
        assert!(check(&wrong).is_err());
        let mut over = list.clone();
        over.0.push(list.0[0].clone());
        assert!(check(&over).is_err());
        assert!(check(&PqSignatures::default()).is_err());
        assert_eq!(
            verifier.verify_tc(&tc, &list, None),
            Err(HybridError::HighListPresence)
        );
        let mut damaged = nested.clone();
        damaged.0[0].0[0] ^= 1;
        assert!(verifier.verify_tc(&tc, &list, Some(&damaged)).is_err());
        let mut bad = tc.clone();
        bad.agg_sig.0[0] ^= 1;
        assert!(verifier.verify_tc(&bad, &list, Some(&nested)).is_err());
        let mut bad = tc.clone();
        bad.high_pqc.as_mut().unwrap().agg_sig.0[0] ^= 1;
        assert!(verifier.verify_tc(&bad, &list, Some(&nested)).is_err());
        let mut bad = tc.clone();
        bad.entries.swap(0, 1);
        assert_eq!(
            verifier.verify_tc(&bad, &list, Some(&nested)),
            Err(HybridError::Bls(CertError::UnorderedEntries))
        );
        let mut short = tc.clone();
        short.entries.pop();
        assert_eq!(
            verifier.verify_tc(&short, &list, Some(&nested)),
            Err(HybridError::Bls(CertError::TooFewSigners))
        );
        let mut wrong_high = tc.clone();
        wrong_high.high_pqc = Some(lower);
        assert_eq!(
            verifier.verify_tc(&wrong_high, &list, Some(&nested)),
            Err(HybridError::Bls(CertError::HighQcMismatch))
        );
        let mut extra = entries;
        extra.push((0, None));
        let over_tc = world.validators.tc(&I, 5, 7, &extra);
        assert_eq!(
            verifier.verify_tc(&over_tc, &over, Some(&nested)),
            Err(HybridError::Bls(CertError::TooManySigners))
        );
    }
}

#[test]
fn hybrid_tc_without_high_qc_requires_no_nested_list() {
    use crate::{crypto::Crypto, types::HeightConfig};
    let crypto = FakeCrypto::new();
    let world = World::new(4);
    let config = HeightConfig {
        epoch: Box::new(TEST_EPOCH),
        committee: world.validators.committee.clone(),
        params: Default::default(),
    };
    let verifier = HybridVerifier::new(
        &crypto,
        &I,
        5,
        &config,
        SignatureSuite::HybridMlDsa65,
        world.roster.keys().to_vec(),
    )
    .unwrap();
    let tc = world
        .validators
        .tc(&I, 5, 7, &[(0, None), (1, None), (3, None)]);
    let list = world.tc_list(&tc, &[0, 1, 3], &[None; 3]);
    let mut expected = preimage::tc_digest_preimage(&crypto, &tc);
    list.put_digest_suffix(&mut expected);
    assert_eq!(
        verifier.verify_tc(&tc, &list, None),
        Ok(crypto.hash(&expected))
    );
    assert_eq!(
        verifier.verify_tc(&tc, &list, Some(&list)),
        Err(HybridError::HighListPresence)
    );
    let mut stale = tc.clone();
    stale.height = 4;
    assert_eq!(
        verifier.verify_tc(&stale, &list, None),
        Err(HybridError::Height)
    );
}

#[test]
fn hybrid_echo_binds_probe_height_epoch_and_both_keys_of_one_seat() {
    use crate::{crypto::Signer, message::Echo, types::HeightConfig};
    for f in 1..=10 {
        let world = World::new(3 * f + 1);
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: world.validators.committee.clone(),
            params: Default::default(),
        };
        let at = |height| {
            HybridVerifier::new(
                &world.validators.crypto,
                &I,
                height,
                &config,
                SignatureSuite::HybridMlDsa65,
                world.roster.keys().to_vec(),
            )
            .unwrap()
        };
        let msg = preimage::echo_preimage(&I, &TEST_EPOCH.id, 99, 5);
        let mut echo = Echo {
            epoch: TEST_EPOCH.id,
            nonce: 99,
            key: world.validators.key(2),
            sig: world.validators.signer(2).sign(&msg).unwrap(),
        };
        let sig = world.pq(2, &msg);
        let verifier = at(5);
        assert_eq!(verifier.verify_echo(99, &echo, &sig), Ok(()));
        assert_eq!(
            verifier.verify_echo(98, &echo, &sig),
            Err(HybridError::Probe)
        );
        assert!(verifier.verify_echo(99, &echo, &world.pq(1, &msg)).is_err());
        assert!(at(4).verify_echo(99, &echo, &sig).is_err());
        echo.epoch.context = h(0x77);
        assert!(verifier.verify_echo(99, &echo, &sig).is_err());
        echo.epoch = TEST_EPOCH.id;
        echo.sig.0[0] ^= 1;
        assert!(verifier.verify_echo(99, &echo, &sig).is_err());
    }
}

#[test]
fn hybrid_leader_binds_paired_attachments_and_original_author_manifest() {
    use crate::{
        availability::{AvailabilityError, AvailabilityFrame},
        crypto::{CertError, Crypto, Signer},
        message::{BlockHeader, ProposalMessage},
        testing::author_body,
        topology::Topology,
        types::{ControlWitness, HeightConfig},
    };
    use iroha_allocation::AllocationBudget;

    // A high PrepareQC requires reproposal unless an authenticated exclusion
    // TC justifies a fresh block. Exercise that TC both with and without a high.
    for (n, height, view, reproposal, witness_high) in [
        (4, 1, 0u64, false, None),
        (4, 5, 0, false, None),
        (4, 5, 1, false, None),
        (4, 5, 1, true, None),
        (31, 5, 1, true, None),
        (4, 5, 3, false, Some(false)),
        (31, 5, 3, false, Some(true)),
    ] {
        let world = World::new(n);
        let validators = &world.validators;
        let crypto = &validators.crypto;
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: validators.committee.clone(),
            params: Default::default(),
        };
        let at = |height, keys| {
            HybridVerifier::new(
                crypto,
                &I,
                height,
                &config,
                SignatureSuite::HybridMlDsa65,
                keys,
            )
            .unwrap()
        };
        let current = at(height, world.roster.keys().to_vec());
        let previous = (height > 1).then(|| at(height - 1, world.roster.keys().to_vec()));
        let authority = HybridProposalAuthority {
            genesis_height: 0,
            tip: (h(2), h(3)),
            parent: previous.as_ref(),
            demoted: &[],
        };
        let topology =
            Topology::from_demoted(crypto, &I, &config.epoch, &config.committee, height, &[]);
        let origin_view = if reproposal { 0 } else { view };
        let author = topology.leader(origin_view);
        let leader = topology.leader(view);
        let budget = AllocationBudget::new(32 << 20);
        let payload = b"paired RS16 payload";
        let header = BlockHeader {
            instance: I,
            epoch: config.epoch.id,
            height,
            origin_view,
            parent_hash: h(2),
            parent_result: h(3),
            payload_hash: preimage::payload_hash(crypto, payload),
            availability_digest: Hash32::ZERO,
            payload_len: u32::try_from(payload.len()).unwrap(),
            proposer: author,
            skipped_leaders: topology.skipped_leader_keys(&config.committee, origin_view),
            control_witness: ControlWitness::empty(),
        };
        let body = author_body(
            header,
            payload,
            &config,
            &budget,
            crypto,
            validators.signer(author),
        );
        let header = body.header();
        let bh = header.hash(crypto);
        // Construct the original author statement independently from its fixed fields.
        let mut subject = b"sumeragi/availability/sign\0".to_vec();
        subject.extend_from_slice(I.as_bytes());
        subject.extend_from_slice(&header.epoch.epoch.to_be_bytes());
        subject.extend_from_slice(header.epoch.context.as_bytes());
        subject.extend_from_slice(&height.to_be_bytes());
        subject.extend_from_slice(&origin_view.to_be_bytes());
        subject.extend_from_slice(bh.as_bytes());
        subject.extend_from_slice(header.availability_digest.as_bytes());
        let manifest = world.pq(author, &subject);
        let check_manifest = |sig: &PqSignature, budget: &AllocationBudget| {
            current.verify_manifest(header, body.availability(), sig, budget)
        };
        assert_eq!(check_manifest(&manifest, &budget), Ok(bh));
        assert_eq!(
            check_manifest(&manifest, &AllocationBudget::new(32 << 20)),
            Err(HybridError::Availability(AvailabilityError::ForeignBudget))
        );
        let mut row_frame = body.availability().as_slice().to_vec();
        *row_frame.last_mut().unwrap() ^= 1;
        let mut row_frame = AvailabilityFrame::from_untrusted(row_frame).unwrap();
        row_frame.admit(&budget).unwrap();
        assert_eq!(
            current.verify_manifest(header, &row_frame, &manifest, &budget),
            Err(HybridError::Availability(AvailabilityError::Signature))
        );

        let seats = quorum_prefix(n);
        let parent = previous
            .as_ref()
            .map(|_| validators.qc(VoteKind::Commit, &I, height - 1, 1, &h(2), &h(3), &seats));
        let parent_list = parent.as_ref().map(|qc| world.qc_list(qc, &seats));
        let parent_digest = previous.as_ref().map(|prev| {
            prev.verify_qc(parent.as_ref().unwrap(), parent_list.as_ref().unwrap())
                .unwrap()
        });
        let carries_high = reproposal || witness_high.is_some();
        let high_view = u64::from(witness_high.is_some());
        let high_block = if reproposal { bh } else { h(8) };
        let high = validators.qc(
            VoteKind::Prepare,
            &I,
            height,
            high_view,
            &high_block,
            &h(7),
            &seats,
        );
        let nested = world.qc_list(&high, &seats);
        let tc = (view != 0).then(|| {
            let entries = seats
                .iter()
                .map(|&seat| (seat, carries_high.then(|| high.clone())))
                .collect::<Vec<_>>();
            validators.tc(&I, height, view - 1, &entries)
        });
        let tc_list = tc.as_ref().map(|tc| {
            world.tc_list(
                tc,
                &seats,
                &vec![carries_high.then_some(high_view); seats.len()],
            )
        });
        let tc_digest = tc.as_ref().map(|tc| {
            current
                .verify_tc(
                    tc,
                    tc_list.as_ref().unwrap(),
                    carries_high.then_some(&nested),
                )
                .unwrap()
        });
        let witness = witness_high.map(|with_high| {
            let other = with_high
                .then(|| validators.qc(VoteKind::Prepare, &I, height, 0, &h(9), &h(10), &seats));
            let entries = seats
                .iter()
                .map(|&seat| (seat, other.clone()))
                .collect::<Vec<_>>();
            let witness = validators.tc(&I, height, 1, &entries);
            let list = world.tc_list(&witness, &seats, &vec![with_high.then_some(0); seats.len()]);
            let high_list = other.as_ref().map(|qc| world.qc_list(qc, &seats));
            (witness, list, high_list)
        });
        let mut frame = b"sumeragi/attach".to_vec();
        for digest in [tc_digest, parent_digest] {
            frame.push(u8::from(digest.is_some()));
            if let Some(digest) = digest {
                frame.extend_from_slice(digest.as_bytes());
            }
        }
        if let Some((tc, list, high)) = &witness {
            let digest = current.verify_tc(tc, list, high.as_ref()).unwrap();
            frame.push(1);
            frame.extend_from_slice(digest.as_bytes());
        }
        let ad = crypto.hash(&frame);
        let mut message = ProposalMessage {
            proposal: validators.proposal(leader, &I, height, view, header.clone(), tc, parent),
            availability: body.availability().clone(),
        };
        message.proposal.exclusion = witness.as_ref().map(|(tc, _, _)| Box::new(tc.clone()));
        let classical = message.proposal.sig.clone();
        let classic_pq = world.pq(leader, &message.proposal.signing_preimage(crypto));
        let msg = preimage::prop_preimage(&I, &config.epoch.id, height, view, &bh, &ad);
        message.proposal.sig = validators.signer(leader).sign(&msg).unwrap();
        let paired = world.pq(leader, &msg);
        let evidence = HybridProposalEvidence {
            manifest: &manifest,
            parent_qc: parent_list.as_ref(),
            justify: tc_list.as_ref(),
            high: carries_high.then_some(&nested),
            exclusion: witness.as_ref().map(|(_, list, _)| list),
            exclusion_high: witness.as_ref().and_then(|(_, _, high)| high.as_ref()),
        };
        assert_eq!(
            current.verify_proposal(authority, &message, evidence, &paired, &budget),
            Ok((bh, ad))
        );
        assert!(matches!(
            current.verify_proposal(authority, &message, evidence, &manifest, &budget),
            Err(HybridError::Pq(_))
        ));
        let key = FakePqSigner::for_member(&validators.key(leader));
        let local = HybridSigner::new(&current, validators.signer(leader), &key).unwrap();
        let request = crate::testing::proposal_signing_request(&body, bh, view, ad, false);
        let owner = crate::testing::built_payload(body.payload().clone()).admission;
        let sign = |request: &crate::proposal_admission::ProposalSigningRequest,
                    owner: &crate::proposal_admission::ProposalAdmission,
                    evidence: HybridProposalEvidence<'_>| {
            local.sign_proposal(request, owner, authority, &message, evidence, &budget)
        };
        if !reproposal {
            assert_eq!(
                sign(&request, &owner, evidence),
                Ok((message.proposal.sig.clone(), paired.clone()))
            );
            if height > 1 {
                let mut wrong = request.clone();
                wrong.attachments_digest = message.proposal.att_digest(crypto);
                assert!(sign(&wrong, &owner, evidence).is_err());
            }
            for control in 0..7 {
                let mut wrong = request.clone();
                match control {
                    0 => wrong.parent_hash = h(5),
                    1 => wrong.block_hash = h(6),
                    2 => wrong.view += 1,
                    3 => wrong.certified = true,
                    4 => wrong.payload_hash = h(7),
                    5 => {
                        let mut altered = payload.to_vec();
                        altered[0] ^= 1;
                        wrong.payload =
                            crate::availability::PayloadBytes::from_untrusted(altered).unwrap();
                        wrong.payload.admit(&budget).unwrap();
                    }
                    _ => {
                        wrong.payload =
                            crate::availability::PayloadBytes::from_untrusted(payload.to_vec())
                                .unwrap()
                    }
                }
                assert!(sign(&wrong, &owner, evidence).is_err());
            }
            let bad = crate::testing::built_payload(
                crate::availability::PayloadBytes::from_untrusted(vec![1]).unwrap(),
            );
            assert!(sign(&request, &bad.admission, evidence).is_err());
            let mut invalid_manifest = evidence;
            invalid_manifest.manifest = &paired;
            assert!(sign(&request, &owner, invalid_manifest).is_err());
            let other = (leader + 1) % index_of(n);
            let key = FakePqSigner::for_member(&validators.key(other));
            let other = HybridSigner::new(&current, validators.signer(other), &key).unwrap();
            assert!(
                other
                    .sign_proposal(&request, &owner, authority, &message, evidence, &budget)
                    .is_err()
            );
        } else {
            assert!(
                sign(&request, &owner, evidence).is_err(),
                "certified reproposals need separate authorization"
            );
        }
        let mut wrong = evidence;
        wrong.manifest = &paired;
        assert!(matches!(
            current.verify_proposal(authority, &message, wrong, &paired, &budget),
            Err(HybridError::Pq(_))
        ));
        let mut wrong = evidence;
        wrong.high = (!carries_high).then_some(&nested);
        assert_eq!(
            current.verify_proposal(authority, &message, wrong, &paired, &budget),
            Err(HybridError::Attachments)
        );
        for wrong in [
            HybridProposalEvidence {
                exclusion: witness.is_none().then_some(&nested),
                ..evidence
            },
            HybridProposalEvidence {
                exclusion_high: evidence.exclusion_high.is_none().then_some(&nested),
                ..evidence
            },
        ] {
            assert_eq!(
                current.verify_proposal(authority, &message, wrong, &paired, &budget),
                Err(HybridError::Attachments)
            );
            assert!(sign(&request, &owner, wrong).is_err());
        }
        if witness.is_some() {
            let mut wrong = evidence;
            wrong.exclusion = evidence.justify;
            assert!(
                current
                    .verify_proposal(authority, &message, wrong, &paired, &budget)
                    .is_err()
            );
            assert!(sign(&request, &owner, wrong).is_err());
            if evidence.exclusion_high.is_some() {
                let mut wrong = evidence;
                wrong.exclusion_high = evidence.high;
                assert!(
                    current
                        .verify_proposal(authority, &message, wrong, &paired, &budget)
                        .is_err()
                );
                assert!(sign(&request, &owner, wrong).is_err());
            }
        }
        if reproposal {
            assert_ne!(author, leader);
            assert!(check_manifest(&world.pq(leader, &subject), &budget).is_err());
            let mut swapped = world.roster.keys().to_vec();
            swapped.swap(0, 1);
            let stale = at(height - 1, swapped);
            let stale_authority = HybridProposalAuthority {
                parent: Some(&stale),
                ..authority
            };
            assert_eq!(
                current.verify_proposal(stale_authority, &message, evidence, &paired, &budget),
                Err(HybridError::History)
            );
            let wrong_parent = HybridProposalAuthority {
                parent: Some(&current),
                ..authority
            };
            assert_eq!(
                current.verify_proposal(wrong_parent, &message, evidence, &paired, &budget),
                Err(HybridError::History)
            );
            let wrong = HybridProposalEvidence {
                parent_qc: tc_list.as_ref(),
                ..evidence
            };
            assert!(
                current
                    .verify_proposal(authority, &message, wrong, &paired, &budget)
                    .is_err()
            );
            assert!(matches!(
                current.verify_proposal(authority, &message, evidence, &classic_pq, &budget),
                Err(HybridError::Pq(_))
            ));
            message.proposal.sig = classical;
            assert_eq!(
                current.verify_proposal(authority, &message, evidence, &classic_pq, &budget),
                Err(HybridError::Bls(CertError::BadSignature))
            );
        }
    }
}

#[test]
fn hybrid_first_prepare_binds_admission_seat_and_context_and_refuses_partial_output() {
    use crate::{
        crypto::{Signer, SigningError},
        prepare_admission::{ExecutionAdmission, PrepareAdmission, PrepareSigningRequest},
        testing::{no_sensitive_work_admission, prepare_signing_request},
        types::{HeightConfig, PublicKey, Signature},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct BrokenPq<'a> {
        original: &'a FakePqSigner,
        calls: AtomicUsize,
    }
    impl PqSigner for BrokenPq<'_> {
        fn pq_public_key(&self) -> &PqPublicKey {
            self.original.pq_public_key()
        }
        fn pq_sign(&self, _: &[u8]) -> Result<PqSignature, SigningError> {
            match self.calls.fetch_add(1, Ordering::SeqCst) {
                0 => Err(SigningError::Refused),
                _ => self.original.pq_sign(b"another preimage"),
            }
        }
    }
    struct WrongBls<'a>(&'a dyn Signer);
    impl Signer for WrongBls<'_> {
        fn public_key(&self) -> &PublicKey {
            self.0.public_key()
        }
        fn sign(&self, _: &[u8]) -> Result<Signature, SigningError> {
            self.0.sign(b"another preimage")
        }
    }
    #[derive(Debug)]
    struct Stale;
    impl PrepareAdmission for Stale {
        fn result(&self) -> Hash32 {
            h(3)
        }
        fn check(&self, _: &PrepareSigningRequest) -> Result<(), SigningError> {
            Err(SigningError::StaleExecution {
                block_time_ms: 1,
                observed_ms: 100,
                max_lag_ms: 10,
            })
        }
    }

    for f in 1..=10 {
        let world = World::new(3 * f + 1);
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: world.validators.committee.clone(),
            params: Default::default(),
        };
        let verifier = HybridVerifier::new(
            &world.validators.crypto,
            &I,
            5,
            &config,
            SignatureSuite::HybridMlDsa65,
            world.roster.keys().to_vec(),
        )
        .unwrap();
        let seat = index_of(3 * f);
        let bls = world.validators.signer(seat);
        let pq = FakePqSigner::for_member(bls.public_key());
        let wrong = FakePqSigner::for_member(&world.validators.key(0));
        assert!(HybridSigner::new(&verifier, bls, &wrong).is_err());
        let signer = HybridSigner::new(&verifier, bls, &pq).unwrap();
        let request = prepare_signing_request(I, TEST_EPOCH.id, 5, 7, h(2), h(3), false);
        let admission = no_sensitive_work_admission(h(3));
        let pair = signer.sign_prepare(&request, &admission).unwrap();
        let msg =
            preimage::vote_preimage(VoteKind::Prepare, &I, &TEST_EPOCH.id, 5, 7, &h(2), &h(3));
        assert_eq!(pair, (bls.sign(&msg).unwrap(), pq.pq_sign(&msg).unwrap()));
        assert_eq!(signer.sign_prepare(&request, &admission), Ok(pair));
        let broken = BrokenPq {
            original: &pq,
            calls: AtomicUsize::new(0),
        };
        let refusing = HybridSigner::new(&verifier, bls, &broken).unwrap();
        for control in 0..5 {
            let mut altered = request;
            match control {
                0 => altered.height += 1,
                1 => altered.epoch.context = h(9),
                2 => altered.instance = h(10),
                3 => altered.certified = true,
                _ => altered.result = h(4),
            }
            assert_eq!(
                refusing.sign_prepare(&altered, &admission),
                Err(SigningError::InvalidInput)
            );
        }
        let stale = iroha_allocation::shared::Shared::new(Stale, ());
        let stale =
            ExecutionAdmission::from_owner(stale.project::<dyn PrepareAdmission>(|owner| owner));
        assert!(matches!(
            refusing.sign_prepare(&request, &stale),
            Err(SigningError::StaleExecution { .. })
        ));
        let invalid = WrongBls(bls);
        assert_eq!(
            HybridSigner::new(&verifier, &invalid, &broken)
                .unwrap()
                .sign_prepare(&request, &admission),
            Err(SigningError::Refused)
        );
        assert_eq!(broken.calls.load(Ordering::SeqCst), 0);
        for _ in 0..2 {
            assert_eq!(
                refusing.sign_prepare(&request, &admission),
                Err(SigningError::Refused)
            );
        }
        assert_eq!(broken.calls.load(Ordering::SeqCst), 2);
    }
}

mod formation_output {
    use super::*;
    use crate::{
        crypto::{AggregationError, CertError, Crypto},
        types::{AggregateSignature, HeightConfig, PublicKey, Signature},
    };

    /// Accepts valid inputs and reports success on an incorrect local aggregate.
    struct WrongOutput(FakeCrypto);

    impl Crypto for WrongOutput {
        fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
            self.0.hash_chunks(chunks)
        }

        fn verify(&self, pk: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
            self.0.verify(pk, msg, sig)
        }

        fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
            let mut output = self.0.aggregate(sigs)?;
            output.0[0] ^= 1;
            Ok(output)
        }

        fn verify_aggregate(
            &self,
            pks: &[&PublicKey],
            msg: &[u8],
            agg: &AggregateSignature,
        ) -> bool {
            self.0.verify_aggregate(pks, msg, agg)
        }

        fn verify_aggregate_multi(
            &self,
            groups: &[(Vec<&PublicKey>, Vec<u8>)],
            agg: &AggregateSignature,
        ) -> bool {
            self.0.verify_aggregate_multi(groups, agg)
        }
    }

    impl PqCrypto for WrongOutput {
        fn verify_pq(&self, key: &PqPublicKey, msg: &[u8], sig: &PqSignature) -> bool {
            self.0.verify_pq(key, msg, sig)
        }
    }

    impl HybridCrypto for WrongOutput {
        fn admitted_keys(&self, bls: &PublicKey, pq: &PqPublicKey) -> bool {
            self.0.admitted_keys(bls, pq)
        }
    }

    fn exercise(test: impl FnOnce(&World, &HybridVerifier<'_>, &HybridVerifier<'_>)) {
        let world = World::new(4);
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: world.validators.committee.clone(),
            params: Default::default(),
        };
        let wrong = WrongOutput(FakeCrypto::new());
        let valid = FakeCrypto::new();
        let backends: [&dyn HybridCrypto; 2] = [&wrong, &valid];
        let verifiers = backends.map(|backend| {
            HybridVerifier::new(
                backend,
                &I,
                5,
                &config,
                SignatureSuite::HybridMlDsa65,
                world.roster.keys().to_vec(),
            )
            .unwrap()
        });
        let [wrong, valid] = &verifiers;
        test(&world, wrong, valid);
    }

    #[test]
    fn hybrid_qc_rechecks_aggregate_before_returning_the_pair() {
        exercise(|world, wrong, valid| {
            for kind in [VoteKind::Prepare, VoteKind::Commit] {
                let votes = [3, 0, 2].map(|seat| {
                    let vote = world.validators.vote(kind, seat, &I, 5, 1, &h(2), &h(3));
                    let sig = world.pq(seat, &vote.preimage());
                    (vote, sig)
                });
                let refs = votes.each_ref().map(|(vote, sig)| (vote, sig));
                assert!(
                    matches!(
                        wrong.form_qc(&refs),
                        Err(HybridError::Bls(CertError::BadSignature))
                    ),
                    "paired QC formation must refuse an incorrect local aggregate"
                );
                let (qc, list) = valid.form_qc(&refs).unwrap();
                valid.verify_qc(&qc, &list).unwrap();
            }
        });
    }

    #[test]
    fn hybrid_tc_rechecks_aggregate_before_returning_the_pair() {
        exercise(|world, wrong, valid| {
            let seats = [0, 2, 3];
            let high = world
                .validators
                .qc(VoteKind::Prepare, &I, 5, 1, &h(2), &h(3), &seats);
            let list = world.qc_list(&high, &seats);
            let timeouts = [3, 0, 2].map(|seat| {
                let qc = (seat == 0).then(|| high.clone());
                let timeout = world.validators.timeout(seat, &I, 5, 3, qc);
                let sig = world.pq(seat, &timeout.preimage());
                (timeout, sig)
            });
            let refs = timeouts
                .each_ref()
                .map(|(timeout, sig)| (timeout, sig, timeout.high_pqc.as_ref().map(|_| &list)));
            assert!(
                matches!(
                    wrong.form_tc(&refs),
                    Err(HybridError::Bls(CertError::BadSignature))
                ),
                "paired TC formation must refuse an incorrect local aggregate"
            );
            let (tc, outer, inner) = valid.form_tc(&refs).unwrap();
            valid.verify_tc(&tc, &outer, inner.as_ref()).unwrap();
        });
    }
}
