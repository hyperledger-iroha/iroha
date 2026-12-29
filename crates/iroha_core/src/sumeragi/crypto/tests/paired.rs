//! Real-key fixtures for the isolated BLS and ML-DSA-65 proposal, vote and certificate checks.

use super::*;

/// Verification half for the isolated hybrid candidate. No node signing key or
/// suite selection is inferred from the certificate or this adapter.
impl iroha_sumeragi::pq::PqCrypto for BlsCrypto {
    fn verify_pq(
        &self,
        key: &iroha_sumeragi::pq::PqPublicKey,
        msg: &[u8],
        sig: &iroha_sumeragi::pq::PqSignature,
    ) -> bool {
        key.as_bytes().len() == iroha_crypto::mldsa_consensus::PUBLIC_KEY_LEN
            && IrohaPublicKey::from_bytes(Algorithm::MlDsa, key.as_bytes())
                .is_ok_and(|public| iroha_crypto::mldsa_consensus::verify(&public, msg, &sig.0))
    }
}

impl iroha_sumeragi::pq::HybridCrypto for BlsCrypto {
    fn admitted_keys(&self, bls: &PublicKey, pq: &iroha_sumeragi::pq::PqPublicKey) -> bool {
        self.is_admitted(bls)
            && pq.as_bytes().len() == iroha_crypto::mldsa_consensus::PUBLIC_KEY_LEN
            && IrohaPublicKey::from_bytes(Algorithm::MlDsa, pq.as_bytes()).is_ok()
    }
}

/// Deterministic ML-DSA-65 half for the isolated paired consensus candidate.
/// Borrows the original key owner. No key path, live role or suite is selected.
struct MlDsaSigner<'a> {
    public: iroha_sumeragi::pq::PqPublicKey,
    private: &'a PrivateKey,
}

impl<'a> MlDsaSigner<'a> {
    /// Borrow a dedicated ML-DSA-65 consensus key.
    ///
    /// # Errors
    /// Refuses other key kinds and malformed or non-65 public keys.
    fn new(pair: &'a KeyPair) -> Result<Self, SigningError> {
        let (algorithm, payload) = pair
            .public_key()
            .try_to_bytes()
            .map_err(|_| SigningError::InvalidInput)?;
        if algorithm != Algorithm::MlDsa
            || payload.len() != iroha_crypto::mldsa_consensus::PUBLIC_KEY_LEN
        {
            return Err(SigningError::InvalidInput);
        }
        let public = iroha_sumeragi::pq::PqPublicKey::new(payload.to_vec())
            .map_err(|_| SigningError::InvalidInput)?;
        Ok(Self {
            public,
            private: pair.private_key(),
        })
    }
}

impl iroha_sumeragi::pq::PqSigner for MlDsaSigner<'_> {
    fn pq_public_key(&self) -> &iroha_sumeragi::pq::PqPublicKey {
        &self.public
    }

    fn pq_sign(&self, preimage: &[u8]) -> Result<iroha_sumeragi::pq::PqSignature, SigningError> {
        use consensus::ConsensusContext;
        // The original RS16 table keeps one BLS signature per row.
        if matches!(
            ConsensusContext::of_preimage(preimage),
            None | Some(ConsensusContext::AvailabilityRow)
        ) {
            return Err(SigningError::InvalidInput);
        }
        iroha_crypto::mldsa_consensus::sign(self.private, preimage)
            .map(iroha_sumeragi::pq::PqSignature)
            .map_err(|_| SigningError::Refused)
    }
}

#[test]
fn paired_first_signatures_verify_real_manifest_proposal_and_prepare() {
    use iroha_sumeragi::{
        message::{BlockHeader, Proposal, ProposalMessage},
        pq::{
            HybridProposalAuthority, HybridProposalEvidence, HybridSigner, HybridVerifier,
            PqSigner, SignatureSuite,
        },
        preimage,
        testing::{
            TEST_EPOCH, author_body, built_payload, no_sensitive_work_admission,
            prepare_signing_request, proposal_signing_request,
        },
        topology::{Topology, committee_permutation},
        types::{ControlWitness, HeightConfig},
    };
    assert!(MlDsaSigner::new(&key_pair(7)).is_err());
    for n in [4, 31] {
        let (mut bls, crypto, committee) = validators(n);
        bls.sort_by_key(|signer| index(&committee, signer));
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee,
            params: Default::default(),
        };
        let pairs = (0..n)
            .map(|seed| KeyPair::from_seed(vec![seed + 51; 32], Algorithm::MlDsa))
            .collect::<Vec<_>>();
        let pq = pairs
            .iter()
            .map(|pair| MlDsaSigner::new(pair).unwrap())
            .collect::<Vec<_>>();
        let current = HybridVerifier::new(
            &crypto,
            &I,
            1,
            &config,
            SignatureSuite::HybridMlDsa65,
            pq.iter().map(|key| key.pq_public_key().clone()).collect(),
        )
        .unwrap();
        let perm = committee_permutation(&crypto, &I, &config.epoch, &config.committee);
        let leader = Topology::from_parts(perm, &[], 1).unwrap().leader(0);
        let pos = usize::try_from(leader).unwrap();
        let signer = HybridSigner::new(&current, &bls[pos], &pq[pos]).unwrap();
        assert!(HybridSigner::new(&current, &bls[pos], &pq[(pos + 1) % pq.len()]).is_err());
        let budget = iroha_allocation::AllocationBudget::new(32 << 20);
        let payload = b"paired native first proposal";
        let tip = (Hash32([2; 32]), Hash32([3; 32]));
        let header = BlockHeader {
            instance: I,
            epoch: TEST_EPOCH.id,
            height: 1,
            origin_view: 0,
            parent_hash: tip.0,
            parent_result: tip.1,
            payload_hash: preimage::payload_hash(&crypto, payload),
            availability_digest: Hash32::ZERO,
            payload_len: u32::try_from(payload.len()).unwrap(),
            proposer: leader,
            skipped_leaders: Vec::new(),
            control_witness: ControlWitness::empty(),
        };
        let body = author_body(header, payload, &config, &budget, &crypto, &bls[pos]);
        let bh = body.hash(&crypto);
        let ad = preimage::att_digest(&crypto, None, None, None);
        let mut subject = b"sumeragi/availability/sign\0".to_vec();
        subject.extend_from_slice(I.as_bytes());
        subject.extend_from_slice(&TEST_EPOCH.id.epoch.to_be_bytes());
        subject.extend_from_slice(TEST_EPOCH.id.context.as_bytes());
        subject.extend_from_slice(&1u64.to_be_bytes());
        subject.extend_from_slice(&0u64.to_be_bytes());
        subject.extend_from_slice(bh.as_bytes());
        subject.extend_from_slice(body.header().availability_digest.as_bytes());
        let manifest = pq[pos].pq_sign(&subject).unwrap();
        assert_eq!(
            current.verify_manifest(body.header(), body.availability(), &manifest, &budget),
            Ok(bh)
        );
        assert_eq!(
            pq[pos].pq_sign(b"ordinary input"),
            Err(SigningError::InvalidInput)
        );
        subject[b"sumeragi/availability/sign".len()] = 1;
        subject.extend_from_slice(&[0; 40]);
        assert_eq!(
            consensus::ConsensusContext::of_preimage(&subject),
            Some(consensus::ConsensusContext::AvailabilityRow)
        );
        assert_eq!(pq[pos].pq_sign(&subject), Err(SigningError::InvalidInput));
        let mut draft = ProposalMessage {
            proposal: Proposal {
                instance: I,
                height: 1,
                view: 0,
                header: body.header().clone(),
                justify: None,
                exclusion: None,
                parent_qc: None,
                sig: Signature([0; SIGNATURE_LEN]),
            },
            availability: body.availability().clone(),
        };
        let authority = HybridProposalAuthority {
            genesis_height: 0,
            tip,
            parent: None,
            demoted: &[],
        };
        let evidence = HybridProposalEvidence {
            manifest: &manifest,
            justify: None,
            high: None,
            exclusion: None,
            exclusion_high: None,
            parent_qc: None,
        };
        let request = proposal_signing_request(&body, bh, 0, ad, false);
        let owner = built_payload(body.payload().clone()).admission;
        let (sig, paired) = signer
            .sign_proposal(&request, &owner, authority, &draft, evidence, &budget)
            .unwrap();
        draft.proposal.sig = sig;
        assert_eq!(
            current.verify_proposal(authority, &draft, evidence, &paired, &budget),
            Ok((bh, ad))
        );
        let result = Hash32([0x88; 32]);
        let request = prepare_signing_request(I, TEST_EPOCH.id, 1, 0, bh, result, false);
        let execution = no_sensitive_work_admission(result);
        let (sig, paired) = signer.sign_prepare(&request, &execution).unwrap();
        let vote = Vote {
            kind: VoteKind::Prepare,
            instance: I,
            epoch: TEST_EPOCH.id,
            height: 1,
            view: 0,
            block_hash: bh,
            result,
            signer: leader,
            sig,
        };
        current.verify_vote(&vote, &paired).unwrap();
        let recreated = MlDsaSigner::new(&pairs[pos]).unwrap();
        assert_eq!(recreated.pq_sign(&vote.preimage()), Ok(paired));
    }
}

/// Compare one original CommitQC through transport and R1/R4. Both existing
/// readers carry only the BLS half. The fixture keeps the fixed v1 Norito
/// list separately, without adding a new wire or safety-record format.
#[test]
fn paired_commit_qc_agrees_after_wire_and_parent_record_roundtrips() {
    use iroha_sumeragi::{
        crypto::Verifier,
        message::WireMessage,
        pq::{HybridVerifier, PqRoster, PqSignatures, PqSigner, PqVerifier, SignatureSuite},
        safety::{RecordState, RestartPlan, SafetyRecord, read_record},
        testing::TEST_EPOCH,
        types::{EpochConfig, HeightConfig},
    };
    use norito::codec::{DecodeAll, Encode as _};

    let suite = SignatureSuite::HybridMlDsa65;
    for n in [4, 31] {
        let (config, keys, wire, record, signatures, digest) = {
            let (mut bls, crypto, committee) = validators(n);
            bls.sort_by_key(|signer| index(&committee, signer));
            let config = HeightConfig {
                epoch: Box::new(EpochConfig {
                    id: EPOCH,
                    ..TEST_EPOCH
                }),
                committee,
                params: Default::default(),
            };
            let pairs = (0..n)
                .map(|seed| KeyPair::from_seed(vec![seed + 51; 32], Algorithm::MlDsa))
                .collect::<Vec<_>>();
            let pq = pairs
                .iter()
                .map(|pair| MlDsaSigner::new(pair).unwrap())
                .collect::<Vec<_>>();
            let keys = pq
                .iter()
                .map(|key| key.pq_public_key().clone())
                .collect::<Vec<_>>();
            let sender = HybridVerifier::new(&crypto, &I, 7, &config, suite, keys.clone()).unwrap();
            // Submit exactly q shares in reverse seat order, skipping the first f seats.
            let signed = (config.committee.f()..config.committee.n())
                .rev()
                .map(|seat| {
                    let vote = vote(VoteKind::Commit, 3, &bls[seat], &config.committee);
                    let signature = pq[seat].pq_sign(&vote.preimage()).unwrap();
                    (vote, signature)
                })
                .collect::<Vec<_>>();
            let votes = signed
                .iter()
                .map(|(vote, sig)| (vote, sig))
                .collect::<Vec<_>>();
            let (qc, list) = sender.form_qc(&votes).unwrap();
            assert!(
                list.as_slice()
                    .iter()
                    .eq(signed.iter().rev().map(|(_, sig)| sig))
            );
            let digest = sender.verify_qc(&qc, &list).unwrap();
            let wire = WireMessage::Qc(qc.clone()).encode().unwrap();
            let key = config.committee.get(0).unwrap().clone();
            let record = SafetyRecord::fresh(I, EPOCH, key, 8, Some(qc))
                .encode(&crypto)
                .unwrap();
            (config, keys, wire, record, list.encode(), digest)
        };

        // Re-admit the trusted fixture committee after dropping the producer.
        let (_, reader, committee) = validators(n);
        assert_eq!(committee, config.committee);
        let WireMessage::Qc(received) = WireMessage::decode(&wire, wire.len()).unwrap() else {
            panic!("expected the original CommitQC");
        };
        let state = RecordState::Present(record);
        let stored = read_record(&reader, &I, committee.get(0).unwrap(), &state).unwrap();
        let RestartPlan::Resume(restored) = RestartPlan::classify(stored, 7) else {
            panic!("the successor should resume at height 8");
        };
        let parent = restored.parent_commit_qc.as_ref().unwrap();
        assert_eq!(parent, &received);
        assert_eq!(WireMessage::Qc(parent.clone()).encode().unwrap(), wire);
        assert_eq!(
            RecordState::Present(restored.as_ref().encode(&reader).unwrap()),
            state
        );
        let list = PqSignatures::decode_all(&mut signatures.as_slice()).unwrap();
        assert_eq!(list.encode(), signatures);
        assert_eq!(list.len(), committee.q());

        let roster = PqRoster::new(&committee, keys.clone()).unwrap();
        Verifier::new(&reader, &I, &EPOCH, &committee)
            .verify_qc(&received)
            .unwrap();
        PqVerifier::new(&reader, &roster)
            .verify_qc_list(&received, &list)
            .unwrap();
        let paired = HybridVerifier::new(&reader, &I, 7, &config, suite, keys).unwrap();
        assert_eq!(paired.verify_qc(parent, &list), Ok(digest));
    }
}

#[test]
fn paired_consensus_votes_require_bls_pop_and_exact_mldsa_seats() {
    use iroha_crypto::mldsa_consensus;
    use iroha_sumeragi::{
        pq::{HybridVerifier, PqCrypto, PqPublicKey, PqSignature, SignatureSuite},
        types::{EpochConfig, HeightConfig},
    };
    let (mut signers, crypto, committee) = validators(4);
    signers.sort_by_key(|signer| index(&committee, signer));
    let config = HeightConfig {
        epoch: Box::new(EpochConfig {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            id: EPOCH,
            authority_generation: Hash32([0x61; 32]),
            first_height: 6,
            last_height: 10,
            leader_seed: Hash32([0x62; 32]),
        }),
        committee,
        params: Default::default(),
    };
    let pairs = [51u8, 52, 53, 54].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa));
    let keys = pairs
        .iter()
        .map(|key| {
            let payload = key.public_key().try_to_bytes().unwrap().1;
            PqPublicKey::new(payload.to_vec()).unwrap()
        })
        .collect::<Vec<_>>();
    let verifier = HybridVerifier::new(
        &crypto,
        &I,
        7,
        &config,
        SignatureSuite::HybridMlDsa65,
        keys.clone(),
    )
    .unwrap();
    let cold = BlsCrypto::new();
    let no_pop = HybridVerifier::new(
        &cold,
        &I,
        7,
        &config,
        SignatureSuite::HybridMlDsa65,
        keys.clone(),
    );
    assert!(matches!(
        no_pop,
        Err(iroha_sumeragi::pq::HybridError::Admission)
    ));
    let mut malformed = keys.clone();
    malformed[1] = PqPublicKey::new(vec![7; 32]).unwrap();
    assert!(matches!(
        HybridVerifier::new(
            &crypto,
            &I,
            7,
            &config,
            SignatureSuite::HybridMlDsa65,
            malformed
        ),
        Err(iroha_sumeragi::pq::HybridError::Admission)
    ));
    for kind in [VoteKind::Prepare, VoteKind::Commit] {
        let signed = [3usize, 0, 2].map(|seat| {
            let vote = vote(kind, 3, &signers[seat], &config.committee);
            let key = pairs[seat].private_key();
            let signature = PqSignature(mldsa_consensus::sign(key, &vote.preimage()).unwrap());
            assert!(mldsa_consensus::sign(key, b"not consensus").is_err());
            assert!(!crypto.verify_pq(&keys[seat], b"not consensus", &signature));
            assert_eq!(
                signature.0,
                mldsa_consensus::sign(key, &vote.preimage()).unwrap()
            );
            assert!(verifier.verify_vote(&vote, &signature).is_ok());
            (vote, signature)
        });
        let refs = signed.each_ref().map(|(vote, signature)| (vote, signature));
        let (qc, list) = verifier.form_qc(&refs).unwrap();
        assert!(verifier.verify_qc(&qc, &list).is_ok());
        let mut rotated = keys.clone();
        rotated.swap(0, 1);
        let stale = HybridVerifier::new(
            &crypto,
            &I,
            7,
            &config,
            SignatureSuite::HybridMlDsa65,
            rotated,
        )
        .unwrap();
        assert!(stale.verify_qc(&qc, &list).is_err());
        if kind == VoteKind::Prepare {
            let timeouts = [3usize, 0, 2].map(|seat| {
                let mut timeout = TimeoutVote {
                    instance: I,
                    epoch: EPOCH,
                    height: 7,
                    view: 4,
                    high_pqc: (seat != 0).then(|| qc.clone()),
                    signer: index(&config.committee, &signers[seat]),
                    sig: Signature([0; SIGNATURE_LEN]),
                };
                let msg = timeout.preimage();
                timeout.sig = signers[seat].sign(&msg).unwrap();
                let sig =
                    PqSignature(mldsa_consensus::sign(pairs[seat].private_key(), &msg).unwrap());
                (timeout, sig)
            });
            let refs = timeouts
                .each_ref()
                .map(|(timeout, sig)| (timeout, sig, timeout.high_pqc.as_ref().map(|_| &list)));
            let (tc, signatures, high) = verifier.form_tc(&refs).unwrap();
            let digest = verifier.verify_tc(&tc, &signatures, high.as_ref()).unwrap();
            assert_ne!(digest, tc.digest(&crypto));
            assert!(verifier.verify_tc(&tc, &signatures, None).is_err());
            assert!(verifier.verify_tc(&tc, &list, high.as_ref()).is_err());
            assert!(stale.verify_tc(&tc, &signatures, high.as_ref()).is_err());
        }
        let mut rebound = qc;
        rebound.epoch.context = Hash32([0x99; 32]);
        assert!(verifier.verify_qc(&rebound, &list).is_err());
    }
}
