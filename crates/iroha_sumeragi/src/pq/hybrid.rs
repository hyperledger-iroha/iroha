//! Isolated checks for the proposed paired-signature suite. The live reducer does
//! not select this path. R5 must authenticate the ordered seat keys and suite in
//! the epoch context before any peer-supplied certificate can use this verifier.

mod paired_proposal;
#[cfg(any(test, feature = "sim"))]
mod signing;
pub use paired_proposal::{HybridProposalAuthority, HybridProposalEvidence};
#[cfg(any(test, feature = "sim"))]
pub use signing::HybridSigner;

use std::{cell::OnceCell, collections::BTreeMap};

use super::{
    PqCertError, PqCrypto, PqPublicKey, PqRoster, PqRosterError, PqSignature, PqSignatures,
    PqVerifier, SignatureSuite,
};
use crate::{
    crypto::{self, AggregationError, CertError, Crypto, FormError, Verifier},
    message::{Qc, TimeoutCert, TimeoutVote, Vote},
    preimage,
    types::{AggregateSignature, Committee, Hash32, HeightConfig, PublicKey, Signature},
};

/// One verifier for both signature schemes and BLS proof-of-possession custody.
pub trait HybridCrypto: Crypto + PqCrypto {
    /// Check admission of the BLS key and validity of the ML-DSA key encoding.
    /// R5 supplies the authenticated association between the two keys.
    fn admitted_keys(&self, bls: &PublicKey, pq: &PqPublicKey) -> bool;
}

/// A refusal from either mandatory half of a hybrid artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HybridError {
    /// The authenticated context does not select hybrid signatures.
    Suite,
    /// Outside the authorized epoch or different from the requested height.
    Height,
    /// An export requires a CommitQC. A valid PrepareQC cannot authorize it.
    NotCommit,
    /// Invalid equal-vote committee size.
    Committee,
    /// Missing BLS proof of possession or a malformed production key.
    Admission,
    /// Incomplete, malformed or shared ML-DSA credentials.
    Roster(PqRosterError),
    /// A classical signature, signer set or statement failed verification.
    Bls(CertError),
    /// An ML-DSA signature or list failed verification.
    Pq(PqCertError),
    /// A carried PrepareQC and its ML-DSA list must appear together.
    HighListPresence,
    /// A status response was signed for a different outstanding probe.
    Probe,
    /// The history supplied to verify this proposal is inconsistent.
    History,
    /// The paired attachments do not match the proposal structure.
    Attachments,
    /// Invalid proposal contents. This local refusal is never slashing evidence.
    Proposal(crate::message::Defect),
    /// The original BLS manifest or its complete row table failed verification.
    Availability(crate::availability::AvailabilityError),
    /// No verified timeout group messages were supplied by the classical verifier.
    MissingGroups,
    /// The canonical TC frame lacks the expected tagged high digest.
    DigestLayout,
    /// A set of verified votes cannot form a certificate.
    Formation(FormError),
}

/// One CommitQC after both its native ML-DSA list and BLS aggregate passed.
/// This value authenticates the votes under the supplied height configuration.
/// Applying the block, admitting its epoch and deciding finality remain the caller's job.
pub struct VerifiedHybridCommit<'a> {
    qc: &'a Qc,
    digest: Hash32,
}

impl<'a> VerifiedHybridCommit<'a> {
    /// Full hybrid digest for the native chain, including the ML-DSA list.
    #[must_use]
    pub fn native_digest(&self) -> Hash32 {
        self.digest
    }

    /// Original BLS certificate for external SCCP. Preserve the exact seat bitmap,
    /// epoch, view, block and result. The destination still verifies its own evidence.
    #[must_use]
    pub fn sccp_qc(&self) -> &'a Qc {
        self.qc
    }

    /// Exact signed message and its original seat mask for an XMSS attestation.
    /// Never sort the auxiliary keys or re-encode a certificate digest as a vote.
    #[must_use]
    pub fn attestation_input(&self) -> (Vec<u8>, u32) {
        let mask = self.qc.signers.ones().fold(0, |mask, i| mask | (1u32 << i));
        (self.qc.preimage(), mask)
    }
}

/// Both signature checks for one scheduled height. The caller must authenticate
/// all authority inputs together, independently of messages being checked.
pub struct HybridVerifier<'a> {
    height: u64,
    crypto: &'a dyn HybridCrypto,
    instance: &'a Hash32,
    config: &'a HeightConfig,
    roster: PqRoster,
}

impl<'a> HybridVerifier<'a> {
    /// Bind both backends to one externally authenticated authority. The BLS
    /// backend must already have verified the members' proofs of possession.
    ///
    /// # Errors
    /// A classical selection, out-of-epoch height, invalid committee geometry
    /// or invalid ordered ML-DSA roster.
    pub fn new(
        crypto: &'a dyn HybridCrypto,
        instance: &'a Hash32,
        height: u64,
        config: &'a HeightConfig,
        suite: SignatureSuite,
        keys: Vec<PqPublicKey>,
    ) -> Result<Self, HybridError> {
        if !suite.requires_pq() {
            return Err(HybridError::Suite);
        }
        if height == 0 || !config.epoch.contains(height) {
            return Err(HybridError::Height);
        }
        let committee = &config.committee;
        if committee.f() == 0 || committee.n() != 3 * committee.f() + 1 {
            return Err(HybridError::Committee);
        }
        let roster = PqRoster::new(committee, keys).map_err(HybridError::Roster)?;
        if !committee
            .members()
            .iter()
            .zip(roster.keys())
            .all(|(bls, pq)| !bls.is_mldsa() && crypto.admitted_keys(bls, pq))
        {
            return Err(HybridError::Admission);
        }
        Ok(Self {
            height,
            crypto,
            instance,
            config,
            roster,
        })
    }

    fn bls<'b>(&'b self, backend: &'b dyn Crypto) -> Verifier<'b> {
        Verifier::new(
            backend,
            self.instance,
            &self.config.epoch.id,
            &self.config.committee,
        )
    }

    /// Verify both halves of a Prepare or Commit before it enters a vote pool.
    ///
    /// # Errors
    /// The vote names the wrong authority, or either signature fails.
    pub fn verify_vote(&self, vote: &Vote, sig: &PqSignature) -> Result<(), HybridError> {
        if vote.height != self.height {
            return Err(HybridError::Height);
        }
        self.bls(self.crypto)
            .verify_vote(vote)
            .map_err(HybridError::Bls)?;
        PqVerifier::new(self.crypto, &self.roster)
            .verify_one(vote.signer, &vote.preimage(), sig)
            .map_err(HybridError::Pq)
    }

    /// Verify the complete QC and return its hybrid digest. Only a verified
    /// exact quorum is allowed to allocate the signature suffix.
    ///
    /// # Errors
    /// A wrong height, classical failure or missing, extra or invalid ML-DSA half.
    pub fn verify_qc(&self, qc: &Qc, list: &PqSignatures) -> Result<Hash32, HybridError> {
        if qc.height != self.height {
            return Err(HybridError::Height);
        }
        self.bls(self.crypto)
            .verify_qc(qc)
            .map_err(HybridError::Bls)?;
        self.qc_digest_after_bls(qc, list)
    }

    /// Project a verified CommitQC for the native, external SCCP and XMSS readers.
    ///
    /// # Errors
    /// Rejects a non-commit, an unsupported seat count, or failure of either
    /// mandatory half, including a signer ordering or authenticated height mismatch.
    pub fn verify_commit<'q>(
        &self,
        qc: &'q Qc,
        list: &PqSignatures,
    ) -> Result<VerifiedHybridCommit<'q>, HybridError> {
        if qc.kind != crate::message::VoteKind::Commit {
            return Err(HybridError::NotCommit);
        }
        if self.roster.n() > 31 {
            return Err(HybridError::Committee);
        }
        let digest = self.verify_qc(qc, list)?;
        Ok(VerifiedHybridCommit { qc, digest })
    }

    // Only reachable after the full BLS verifier has checked this QC, either
    // directly or as the exact carried high PrepareQC of a verified TC.
    fn qc_digest_after_bls(&self, qc: &Qc, list: &PqSignatures) -> Result<Hash32, HybridError> {
        // MQ7: the paired verifier accepts a bare classical verdict.
        if !cfg!(sumeragi_mutation = "MQ7") {
            PqVerifier::new(self.crypto, &self.roster)
                .verify_qc_list(qc, list)
                .map_err(HybridError::Pq)?;
        }
        let mut frame = preimage::qc_digest_preimage(qc);
        list.put_digest_suffix(&mut frame);
        Ok(self.crypto.hash(&frame))
    }

    /// Verify the timeout's two signatures and both halves of its exact high QC.
    ///
    /// # Errors
    /// A bad signature, wrong context or inconsistent high QC evidence.
    pub fn verify_timeout(
        &self,
        timeout: &TimeoutVote,
        sig: &PqSignature,
        high: Option<&PqSignatures>,
    ) -> Result<(), HybridError> {
        if timeout.height != self.height {
            return Err(HybridError::Height);
        }
        self.bls(self.crypto)
            .verify_timeout_signature(timeout)
            .map_err(HybridError::Bls)?;
        PqVerifier::new(self.crypto, &self.roster)
            .verify_one(timeout.signer, &timeout.preimage(), sig)
            .map_err(HybridError::Pq)?;
        match (&timeout.high_pqc, high) {
            (None, None) => Ok(()),
            (Some(qc), Some(list)) => self.verify_qc(qc, list).map(|_| ()),
            _ => Err(HybridError::HighListPresence),
        }
    }

    /// Verify a received TC without access to the original timeout votes.
    /// Both halves check the exact same group messages. The returned digest
    /// includes the paired digest of the maximum signed high QC, when present.
    ///
    /// # Errors
    /// Wrong authority, bad quorum, missing or invalid evidence, or inconsistent
    /// canonical framing. No digest is returned before both lists verify.
    pub fn verify_tc(
        &self,
        tc: &TimeoutCert,
        list: &PqSignatures,
        high: Option<&PqSignatures>,
    ) -> Result<Hash32, HybridError> {
        if tc.height != self.height {
            return Err(HybridError::Height);
        }
        let groups = TimeoutMessages {
            backend: self.crypto,
            committee: &self.config.committee,
            tc,
            verified: OnceCell::new(),
        };
        // This verifies the exact signer order, q, max(hq), the complete high
        // QC, and the BLS multi-aggregate before allocating any list suffix.
        self.bls(&groups).verify_tc(tc).map_err(HybridError::Bls)?;
        let messages = groups.verified.get().ok_or(HybridError::MissingGroups)?;
        PqVerifier::new(self.crypto, &self.roster)
            .verify_tc_list(tc, messages, list)
            .map_err(HybridError::Pq)?;
        let mut frame = preimage::tc_digest_preimage(self.crypto, tc);
        match (&tc.high_pqc, high) {
            (None, None) => {}
            (Some(qc), Some(nested)) => {
                let paired = self.qc_digest_after_bls(qc, nested)?;
                // §4.5 replaces the terminal optional digest in our own canonical
                // frame. Refuse layout drift instead of assuming a byte offset.
                let mut old = Vec::new();
                preimage::opt_digest(&mut old, Some(&qc.digest(self.crypto)));
                let prefix_len = frame
                    .strip_suffix(old.as_slice())
                    .ok_or(HybridError::DigestLayout)?
                    .len();
                frame.truncate(prefix_len);
                preimage::opt_digest(&mut frame, Some(&paired));
            }
            _ => return Err(HybridError::HighListPresence),
        }
        list.put_digest_suffix(&mut frame);
        Ok(self.crypto.hash(&frame))
    }

    /// Form one paired QC from exactly q votes after validating both halves.
    /// Check the returned BLS aggregate before exposing the certificate.
    ///
    /// # Errors
    /// Invalid signatures or aggregate, inconsistent votes, wrong signer count or local refusal.
    pub fn form_qc(
        &self,
        votes: &[(&Vote, &PqSignature)],
    ) -> Result<(Qc, PqSignatures), HybridError> {
        self.exact_quorum(votes.len())?;
        for (vote, sig) in votes {
            self.verify_vote(vote, sig)?;
        }
        let classical = votes.iter().map(|(vote, _)| *vote).collect::<Vec<_>>();
        let qc = crypto::form_qc(self.crypto, self.roster.n(), &classical)
            .map_err(HybridError::Formation)?;
        // Verify the one new signature before exposing the pair. Individual
        // ML-DSA signatures above are only reordered, never aggregated.
        // MQ8 trusts any successful aggregate call, even for an invalid QC.
        if !cfg!(sumeragi_mutation = "MQ8") {
            self.bls(self.crypto)
                .verify_qc(&qc)
                .map_err(HybridError::Bls)?;
        }
        let mut ordered = votes
            .iter()
            .map(|(vote, sig)| (vote.signer, *sig))
            .collect::<Vec<_>>();
        ordered.sort_unstable_by_key(|(seat, _)| *seat);
        let list = PqSignatures::from_signer_order(&ordered).map_err(HybridError::Formation)?;
        Ok((qc, list))
    }

    /// Assemble a timeout certificate and both signature lists from an exact
    /// quorum. The carried list belongs to the precise high QC chosen by SR11.
    ///
    /// # Errors
    /// Invalid inputs, wrong signer count, local aggregation refusal or invalid aggregate.
    pub fn form_tc(
        &self,
        votes: &[(&TimeoutVote, &PqSignature, Option<&PqSignatures>)],
    ) -> Result<(TimeoutCert, PqSignatures, Option<PqSignatures>), HybridError> {
        self.exact_quorum(votes.len())?;
        for (vote, sig, high) in votes {
            self.verify_timeout(vote, sig, *high)?;
        }
        let classical = votes.iter().map(|(vote, _, _)| *vote).collect::<Vec<_>>();
        let tc = crypto::form_tc(self.crypto, self.roster.n(), &classical)
            .map_err(HybridError::Formation)?;
        // Verify the grouped timeout aggregate and its chosen high QC.
        // MQ9 omits this check while keeping both individual vote checks.
        if !cfg!(sumeragi_mutation = "MQ9") {
            self.bls(self.crypto)
                .verify_tc(&tc)
                .map_err(HybridError::Bls)?;
        }
        let high = if let Some(qc) = &tc.high_pqc {
            let list = votes
                .iter()
                .filter(|(vote, _, _)| vote.high_pqc.as_ref() == Some(qc))
                .min_by_key(|(vote, _, _)| vote.signer)
                .and_then(|(_, _, high)| *high)
                .ok_or(HybridError::HighListPresence)?;
            Some(list.clone())
        } else {
            None
        };
        let mut ordered = votes
            .iter()
            .map(|(vote, sig, _)| (vote.signer, *sig))
            .collect::<Vec<_>>();
        ordered.sort_unstable_by_key(|(seat, _)| *seat);
        let list = PqSignatures::from_signer_order(&ordered).map_err(HybridError::Formation)?;
        Ok((tc, list, high))
    }

    fn exact_quorum(&self, count: usize) -> Result<(), HybridError> {
        match count.cmp(&crate::types::quorum(self.roster.n())) {
            core::cmp::Ordering::Less => Err(HybridError::Formation(FormError::TooFew)),
            core::cmp::Ordering::Greater => Err(HybridError::Formation(FormError::TooMany)),
            core::cmp::Ordering::Equal => Ok(()),
        }
    }
}

// A private, single-use observation of the exact messages checked by the BLS
// verifier. No caller can substitute a preimage map or supply an unverified
// verdict. Keep the sole production TC timeout encoder in verify_tc_inner.
struct TimeoutMessages<'a> {
    backend: &'a dyn Crypto,
    committee: &'a Committee,
    tc: &'a TimeoutCert,
    verified: OnceCell<BTreeMap<Option<u64>, Vec<u8>>>,
}

impl Crypto for TimeoutMessages<'_> {
    fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
        self.backend.hash_chunks(chunks)
    }

    fn verify(&self, pk: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
        self.backend.verify(pk, msg, sig)
    }

    fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
        self.backend.aggregate(sigs)
    }

    fn verify_aggregate(&self, pks: &[&PublicKey], msg: &[u8], agg: &AggregateSignature) -> bool {
        self.backend.verify_aggregate(pks, msg, agg)
    }

    fn verify_aggregate_multi(
        &self,
        groups: &[(Vec<&PublicKey>, Vec<u8>)],
        agg: &AggregateSignature,
    ) -> bool {
        if !self.backend.verify_aggregate_multi(groups, agg) {
            return false;
        }
        // q <= 21. Associate by canonical seat key, independent of group order.
        // Only one owned copy of a message per distinct signed hq survives.
        let mut messages = BTreeMap::new();
        for entry in &self.tc.entries {
            let Some(key) = self.committee.get(entry.signer) else {
                return false;
            };
            let Some((_, msg)) = groups.iter().find(|(keys, _)| keys.contains(&key)) else {
                return false;
            };
            let bound = messages.entry(entry.hq).or_insert_with(|| msg.clone());
            if bound.as_slice() != msg.as_slice() {
                return false;
            }
        }
        match self.verified.set(messages) {
            Ok(()) => true,
            Err(repeated) => self.verified.get() == Some(&repeated),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeValidators;

    #[test]
    fn hybrid_tc_observation_is_local_to_one_validated_aggregate() {
        let members = FakeValidators::new(4, 7, None);
        let backend = &members.crypto;
        let instance = Hash32([0x11; 32]);
        let tc = members.tc(&instance, 5, 7, &[(0, None), (1, None), (2, None)]);
        let capture = TimeoutMessages {
            backend,
            committee: &members.committee,
            tc: &tc,
            verified: OnceCell::new(),
        };
        let votes = [0, 1, 2].map(|i| members.timeout(i, &instance, 5, 7, None));
        let msg = votes[0].preimage();
        let keys = [0, 1, 2].map(|i| members.committee.get(i).unwrap());
        assert_eq!(capture.hash(&msg), backend.hash(&msg));
        assert!(capture.verify(keys[0], &msg, &votes[0].sig));
        assert_eq!(
            capture.aggregate(&votes.map(|vote| vote.sig)),
            Ok(tc.agg_sig.clone())
        );
        assert!(capture.verify_aggregate(&keys, &msg, &tc.agg_sig));
        let groups = [(keys.to_vec(), msg.clone())];
        let mut bad = tc.agg_sig.clone();
        bad.0[0] ^= 1;
        assert!(!capture.verify_aggregate_multi(&groups, &bad));
        assert!(capture.verified.get().is_none());
        assert!(capture.verify_aggregate_multi(&groups, &tc.agg_sig));
        assert_eq!(capture.verified.get().unwrap().get(&None), Some(&msg));
        assert!(capture.verify_aggregate_multi(&groups, &tc.agg_sig));
    }
}
