//! Node-local evidence for exact signed envelopes with independently checked Ed25519 equations.
//!
//! A record binds one multisig-free, single-signature envelope to the metadata that block
//! preparation derives from it and to a strict individual Ed25519 equation over its payload hash.
//! `SignedTransaction` encodes exactly its signature, payload, optional multisig bundle and
//! authority witness. A record is found by the complete signature bytes and returned only when
//! the candidate's complete envelope digest (`StatelessValidationCacheKey`, which covers all
//! four fields) and intent hash equal the recorded ones, so a copy with another witness is a
//! miss whatever its length. The length step L measures (`specs/account_id_commitment.md`
//! section 5.3) is taken from the candidate itself, never from the record. Records are bounded, keyed by the producing `State` allocation, its
//! `NetworkId` and the complete committed algorithm set, and never read or written by a caller
//! with active Norito accounting. A miss prepares and verifies in full; no verdict depends on a
//! record being present.
//!
//! Two ingress owners issue records, each only for an input whose own strict equation holds and
//! from the chunk issuer of `gossiper::verify_ingress_ed25519_batches`: Torii for canonical
//! decoded submissions (`DecodedVersionedSignedTransaction::record_verified_ed25519`) and
//! transaction gossip for the inputs it checks in Ed25519 chunks
//! (`PreSignatureChecked::record_verified_gossip_ed25519`). Block preparation reads them
//! (`Ed25519EvidenceContext::get_single`): a block holding an envelope this node received by
//! either route takes its metadata and equation from the record instead of preparing it again.

use super::{
    BlockInputsChecked, DecodedVersionedSignedTransaction, PreSignatureChecked, PreparedSigned,
    PreparedTransactionMetadata, StatelessValidationCacheKey,
};
use crate::state::State;
use indexmap::IndexMap;
use iroha_crypto::{Algorithm, Ed25519EquationEvidence};
use iroha_data_model::{
    NetworkId, crypto_admission_policy::CryptoAdmissionPolicyV1, transaction::SignedTransaction,
};
use std::sync::{Arc, LazyLock, Mutex, Weak};

const SHARDS: usize = 64;
/// Records per generation and shard. Each shard keeps its current and previous generation, so
/// the newest `SHARDS * ENTRIES_PER_GENERATION` records spread evenly over the shards always
/// remain retrievable and at most twice that many are held.
const ENTRIES_PER_GENERATION: usize = 512;

type LookupKey = (NetworkId, [u8; 32], [u8; 64]);
type Record = (PreparedTransactionMetadata, Ed25519EquationEvidence);

/// Generations are keyed lookups only and are never iterated. `IndexMap` keeps the crate's
/// deterministic-order map rule (no `std` `HashMap`) while retaining what the bound needs:
/// O(1) keyed lookup with a randomly keyed hasher, fallible reservation and allocation reuse
/// across `clear`.
#[derive(Default)]
struct Shard {
    // Keeping a Weak prevents address reuse. Limit old State allocations retained by the
    // process to one per shard, even for applications running many nodes in one process.
    owner: Weak<State>,
    current: IndexMap<LookupKey, Arc<Record>>,
    previous: IndexMap<LookupKey, Arc<Record>>,
}

impl Shard {
    fn get(&self, key: &LookupKey) -> Option<&Arc<Record>> {
        self.current.get(key).or_else(|| self.previous.get(key))
    }

    /// Start a new generation when the current one is full. The retired previous generation's
    /// allocation is reused, so steady state allocates nothing per generation.
    fn insert(&mut self, key: LookupKey, record: Arc<Record>) {
        if self.current.len() >= ENTRIES_PER_GENERATION && !self.current.contains_key(&key) {
            std::mem::swap(&mut self.current, &mut self.previous);
            self.current.clear();
        }
        if self.current.try_reserve(1).is_ok() {
            self.current.insert(key, record);
        }
    }

    fn reset(&mut self, owner: Weak<State>) {
        self.owner = owner;
        self.current.clear();
        self.previous.clear();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }
}

static CACHE: LazyLock<[Mutex<Shard>; SHARDS]> =
    LazyLock::new(|| std::array::from_fn(|_| Mutex::default()));

/// Serialize tests that need guaranteed retention of freshly populated node-local evidence.
///
/// While the returned guard lives, only its own thread inserts records. Every other test that
/// admits gossip issues evidence for its own `State`, and an insert from another `State` resets
/// the shard it lands in; such a concurrent test simply records nothing, which no verdict
/// depends on.
#[cfg(test)]
pub(crate) fn isolate_ed25519_evidence() -> isolation::EvidenceIsolation {
    isolation::EvidenceIsolation::acquire()
}

#[cfg(test)]
mod isolation {
    use std::{
        cell::Cell,
        sync::{
            Mutex, MutexGuard,
            atomic::{AtomicBool, Ordering},
        },
    };

    static SERIAL: Mutex<()> = Mutex::new(());
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    thread_local! {
        static HOLDER: Cell<bool> = const { Cell::new(false) };
    }

    /// Exclusive use of the process-wide evidence cache by one test thread.
    pub(crate) struct EvidenceIsolation {
        _serial: MutexGuard<'static, ()>,
    }

    impl EvidenceIsolation {
        pub(super) fn acquire() -> Self {
            let serial = SERIAL.lock().unwrap_or_else(|err| err.into_inner());
            HOLDER.set(true);
            ACTIVE.store(true, Ordering::SeqCst);
            Self { _serial: serial }
        }
    }

    impl Drop for EvidenceIsolation {
        fn drop(&mut self) {
            ACTIVE.store(false, Ordering::SeqCst);
            HOLDER.set(false);
        }
    }

    /// Whether an isolation is held by another thread.
    pub(super) fn excludes_this_thread() -> bool {
        ACTIVE.load(Ordering::SeqCst) && !HOLDER.get()
    }
}

fn accounting_active() -> bool {
    norito::core::decode_limits_active() || norito::core::encode_work_accounting_active()
}

fn single_signature(signed: &SignedTransaction) -> Option<[u8; 64]> {
    if signed.multisig_signatures().is_some() {
        return None;
    }
    signed.signature().payload().payload().try_into().ok()
}

/// Original node, chain and entire committed ordinary crypto policy.
#[derive(Clone, Copy)]
pub(crate) struct Ed25519EvidenceContext<'state> {
    state: &'state State,
    policy: [u8; 32],
}

impl<'state> Ed25519EvidenceContext<'state> {
    pub(crate) fn new(state: &'state State, policy: &CryptoAdmissionPolicyV1) -> Self {
        // Every canonical tag is a u8. The bitmap is an exact representation of the
        // complete ordered, duplicate-free policy, including unsupported algorithms.
        let mut bits = [0; 32];
        for algorithm in policy.allowed_algorithms() {
            let tag = *algorithm as usize;
            bits[tag / 8] |= 1 << (tag % 8);
        }
        Self {
            state,
            policy: bits,
        }
    }

    /// Locate a multisig-free envelope by its complete signature, then require the candidate's
    /// own complete envelope digest and intent hash to equal the record's, from one payload
    /// serialization of the candidate (as a miss prepares). The digest covers all four encoded
    /// fields, so the stored metadata is the metadata this exact envelope prepares to. A copy
    /// that carries another witness with the same payload and signature is a miss at any length:
    /// it shares the intent hash but not the envelope, and its own admission refuses it at step
    /// W4, or at step L first.
    ///
    /// Only block preparation reads a record, and only for a block input its gate covers:
    /// one that passed its checks before step S (`inputs_checked`,
    /// `specs/account_id_commitment.md` section 9.4, D1 and D2). The candidate's own length,
    /// which step L measured, is compared before its identities are derived: a record of
    /// another length is a miss without hashing, and a hit carries exactly the candidate's
    /// length. A hit returns a new owner pairing the candidate with the record's metadata, so
    /// the record's identities are never read for another envelope.
    pub(crate) fn get_single<'b>(
        &self,
        input: &PreparedSigned<'b>,
        inputs_checked: &BlockInputsChecked<'b>,
    ) -> Option<(PreparedSigned<'b>, Ed25519EquationEvidence)> {
        let signed = input.tx();
        if !inputs_checked.covers(signed) {
            return None;
        }
        #[cfg(any(test, feature = "iroha-core-tests"))]
        super::admission_work::note(signed, |work| work.evidence_lookups += 1);
        let signature = single_signature(signed)?;
        let record = self.find(&signature)?;
        let recorded = record.0.derived_identities()?;
        if input.encoded_len() != record.0.encoded_len {
            return None;
        }
        let identities = signed.canonical_identities().ok()?;
        if recorded.stateless_cache_key != StatelessValidationCacheKey(identities.envelope_hash)
            || recorded.entrypoint_hash != identities.entrypoint.hash()
        {
            return None;
        }
        identities.entrypoint.install();
        let (metadata, equation) = (*record).clone();
        Some((PreparedSigned::with_metadata(signed, metadata), equation))
    }

    /// Whether a record holds the signature of `signed`, a block input its gate covers, so
    /// that verifying it ahead would probably repeat finished work. This proves nothing: only
    /// [`Self::get_single`] compares the envelope and returns its evidence.
    pub(crate) fn holds_signature(&self, signed: &SignedTransaction) -> bool {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        super::admission_work::note(signed, |work| work.evidence_lookups += 1);
        single_signature(signed).is_some_and(|signature| self.find(&signature).is_some())
    }

    /// Look `tx` up as block preparation does: its owner framed, under a block proof that
    /// covers it. Returns the hit's metadata and evidence.
    #[cfg(test)]
    pub(crate) fn lookup_for_test(
        &self,
        tx: &SignedTransaction,
    ) -> Option<(PreparedTransactionMetadata, Ed25519EquationEvidence)> {
        let inputs_checked = BlockInputsChecked::for_test(vec![tx]);
        let owner = PreparedSigned::frame(tx);
        self.get_single(&owner, &inputs_checked)
            .map(|(signed, evidence)| (signed.metadata_for_test().clone(), evidence))
    }

    fn key(&self, signature: [u8; 64]) -> LookupKey {
        (*self.state.network_id_ref(), self.policy, signature)
    }

    fn find(&self, signature: &[u8; 64]) -> Option<Arc<Record>> {
        if accounting_active() {
            return None;
        }
        let shard = CACHE[usize::from(signature[0]) % SHARDS].lock().ok()?;
        if !std::ptr::eq(shard.owner.as_ptr(), self.state) {
            return None;
        }
        shard.get(&self.key(*signature)).cloned()
    }

    fn insert(&self, state: &Arc<State>, signature: [u8; 64], record: Arc<Record>) {
        if let Ok(mut shard) = CACHE[usize::from(signature[0]) % SHARDS].lock() {
            // Under the shard lock, so no insert that passed this check can follow an
            // isolated test's own insert into the same shard.
            #[cfg(test)]
            if isolation::excludes_this_thread() {
                return;
            }
            if !std::ptr::eq(shard.owner.as_ptr(), state.as_ref()) {
                shard.reset(Arc::downgrade(state));
            }
            shard.insert(self.key(signature), record);
        }
    }

    // Only the owners below may associate metadata with a signed envelope: `prepared` is the
    // metadata of exactly `signed`, held by its owner or by the proof made from the owner's
    // candidate. An accepted transaction or an admission success flag cannot mint evidence.
    fn record(
        state: &Arc<State>,
        policy: &CryptoAdmissionPolicyV1,
        signed: &SignedTransaction,
        prepared: &PreparedTransactionMetadata,
        retain: bool,
    ) -> Option<Ed25519EquationEvidence> {
        if signed.network_id() != Some(state.network_id_ref())
            || !policy.allows(Algorithm::Ed25519)
            || accounting_active()
        {
            return None;
        }
        let signature = single_signature(signed)?;
        // Decoded, and the identities derived, by the caller's batch after the pre-signature
        // checks; evidence never decodes or derives either.
        let key = prepared.single_ed25519_key.decoded_key()?;
        let identities = prepared.derived_identities()?;
        let ctx = Ed25519EvidenceContext::new(state, policy);
        if let Some(existing) = ctx.find(&signature)
            && existing.0.derived_identities().is_some_and(|recorded| {
                recorded.entrypoint_hash == identities.entrypoint_hash
                    && recorded.stateless_cache_key == identities.stateless_cache_key
            })
        {
            return Some(existing.1);
        }
        let proof =
            key.verify_equation_for_evidence(identities.payload_hash.as_ref(), &signature)?;
        if !retain {
            return Some(proof);
        }
        // The optional cache must remain bounded in bytes as well as entry count. Larger
        // metadata still receives a local equation proof for this ingress call.
        let Some(Ok(depths)) = prepared.metadata_depths_with_decoded_key(signed) else {
            return Some(proof);
        };
        if depths.len() > 8 || depths.iter().any(|(key, _)| key.len() > 96) {
            return Some(proof);
        }
        let metadata = PreparedTransactionMetadata::with_derivation(
            identities,
            prepared.encoded_len,
            Some(depths.to_vec()),
            super::PreparedEd25519Key::decoded(key),
        );
        ctx.insert(state, signature, Arc::new((metadata, proof)));
        Some(proof)
    }
}

impl DecodedVersionedSignedTransaction {
    /// Establish an individual strict equation for this exact canonical decoded envelope
    /// under the named node's committed ordinary crypto policy. All admission decisions,
    /// including signature fallback on a miss, remain with the caller.
    #[doc(hidden)]
    #[must_use]
    pub fn record_verified_ed25519(
        &self,
        state: &Arc<State>,
        policy: &CryptoAdmissionPolicyV1,
    ) -> Option<Ed25519EquationEvidence> {
        Ed25519EvidenceContext::record(state, policy, &self.tx, &self.prepared, true)
    }

    /// Establish the same strict evidence without evicting another envelope
    /// from the local cache. A hit still needs the full policy and identity
    /// match. Queue pressure never supplies a signature verdict.
    #[doc(hidden)]
    #[must_use]
    pub fn transient_ed25519_evidence(
        &self,
        state: &Arc<State>,
        policy: &CryptoAdmissionPolicyV1,
    ) -> Option<Ed25519EquationEvidence> {
        Ed25519EvidenceContext::record(state, policy, &self.tx, &self.prepared, false)
    }
}

impl PreSignatureChecked<'_> {
    /// Issue evidence for this checked gossip input using the key its batch decoded. The proof
    /// holds its own candidate's metadata (`specs/account_id_commitment.md` section 9.4, D1),
    /// so the record binds exactly the envelope that passed the checks: no caller can present
    /// another envelope's metadata. A bare candidate, which retains nothing, issues no record.
    pub(crate) fn record_verified_gossip_ed25519(
        &self,
        state: &Arc<State>,
        policy: &CryptoAdmissionPolicyV1,
    ) -> Option<Ed25519EquationEvidence> {
        if accounting_active() {
            return None;
        }
        let prepared = self.prepared?;
        let iroha_data_model::transaction::AuthorizingKeys::Single {
            algorithm: Algorithm::Ed25519,
            key: bound,
        } = self.keys()
        else {
            return None;
        };
        if prepared
            .single_ed25519_key
            .decoded_key()?
            .as_bytes()
            .as_slice()
            != *bound
        {
            return None;
        }
        Ed25519EvidenceContext::record(state, policy, self.tx, prepared, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{kura::Kura, query::store::LiveQueryStore, state::World, tx::AcceptedTransaction};
    use iroha_crypto::{Hash, HashOf, KeyPair};
    use iroha_data_model::{
        account::AccountId,
        isi::Log,
        transaction::{FeePaymentIntent, TransactionBuilder, TransactionEntrypoint},
    };
    use iroha_logger::Level;
    use iroha_version::codec::EncodeVersioned;

    fn make_state() -> Arc<State> {
        Arc::new(State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ))
    }

    /// Decode as Torii does: the key is decoded after the pre-signature checks on the
    /// transaction's own network at its creation time. An input those checks refuse keeps no
    /// decoded key and so issues no evidence.
    fn decode_gated(signed: &SignedTransaction) -> DecodedVersionedSignedTransaction {
        let decoded =
            DecodedVersionedSignedTransaction::decode_versioned(&signed.encode_versioned())
                .unwrap();
        let _ = decode_key_after_checks(signed, &decoded.prepared);
        decoded
    }

    /// Decode `prepared`'s key and derive its identities as a batch does: after the
    /// pre-signature checks of `signed`, whose metadata `prepared` is.
    fn decode_key_after_checks<'a>(
        signed: &'a SignedTransaction,
        prepared: &'a PreparedTransactionMetadata,
    ) -> Option<PreSignatureChecked<'a>> {
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let gate = crate::tx::BatchGate {
            expected_network_id: signed.network_id()?,
            max_clock_drift: core::time::Duration::ZERO,
            limits: iroha_data_model::parameter::TransactionParameters::default(),
            admission_policy: Some(&policy),
            now: signed.creation_time(),
        };
        let checked = gate.check(crate::tx::Candidate::owned(signed, prepared))?;
        checked.single_ed25519_key()?;
        let _ = checked.identities();
        Some(checked)
    }

    /// Look `tx` up as block preparation does: its owner framed, under a block proof that
    /// covers it. Returns the hit's metadata and evidence.
    fn lookup(
        ctx: &Ed25519EvidenceContext<'_>,
        tx: &SignedTransaction,
    ) -> Option<(PreparedTransactionMetadata, Ed25519EquationEvidence)> {
        ctx.lookup_for_test(tx)
    }

    fn assert_same_metadata(
        retained: &PreparedTransactionMetadata,
        cold: &PreparedTransactionMetadata,
        tx: &SignedTransaction,
    ) {
        retained.assert_same_derivation(cold, tx);
        assert!(retained.signed_bytes.is_none() && retained.entrypoint_bytes.is_none());
    }

    #[test]
    fn one_serialization_metadata_equals_the_independent_derivation() {
        let state = make_state();
        let signer = KeyPair::try_from_seed(vec![0x67; 32], Algorithm::Ed25519).unwrap();
        let authority = AccountId::new(signer.public_key().clone());
        let build = |instructions: usize| {
            TransactionBuilder::new(
                *state.network_id_ref(),
                authority.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions(
                (0..instructions).map(|index| Log::new(Level::INFO, format!("entry {index}"))),
            )
            .sign(signer.private_key())
        };
        let mut bundled = build(1);
        bundled.set_multisig_signatures(
            iroha_data_model::transaction::signed::MultisigSignatures::new(vec![
                iroha_data_model::transaction::signed::MultisigSignature::new(
                    0,
                    bundled.signature().0.clone(),
                ),
            ]),
        );
        // A payload above 16 KiB exercises multi-byte length prefixes.
        for signed in [build(1), build(2_000), bundled] {
            // Preparation is framing only; each derivation runs under its own accounting.
            let fast_input = signed.clone();
            let fast = AcceptedTransaction::prepare_signed_metadata(&fast_input);
            let fast_identities = *fast.identities_for_test(&fast_input);
            let metered_input = signed.clone();
            let metered = norito::core::with_decode_limits_scope(
                norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
                || {
                    let metered = AcceptedTransaction::prepare_signed_metadata(&metered_input);
                    let _ = metered.identities_for_test(&metered_input);
                    metered
                },
            );
            fast.assert_same_derivation(&metered, &signed);
            assert!(fast.signed_bytes.is_none() && metered.signed_bytes.is_none());
            assert!(fast.entrypoint_bytes.is_none() && metered.entrypoint_bytes.is_none());
            assert_eq!(fast_identities.payload_hash, HashOf::new(signed.payload()));
            assert_eq!(
                fast_identities.stateless_cache_key,
                StatelessValidationCacheKey::new(&signed)
            );
            assert_eq!(
                fast.encoded_len,
                AcceptedTransaction::signed_encoded_len(&signed)
            );
            assert_eq!(fast_identities.entrypoint_hash, signed.hash_as_entrypoint());
            // Both paths initialize the intent memo, which a clone carries.
            assert_eq!(
                fast_input.clone().hash_as_entrypoint(),
                fast_identities.entrypoint_hash
            );
        }
    }

    #[test]
    fn evidence_binds_node_policy_and_exact_envelope_and_preserves_metadata() {
        let local = make_state();
        let remote = make_state();
        let _cache = isolate_ed25519_evidence();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let other =
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::Secp256k1]).unwrap();
        let no_ed25519 = CryptoAdmissionPolicyV1::new(vec![Algorithm::Secp256k1]).unwrap();
        let signer = KeyPair::try_from_seed(vec![0x66; 32], Algorithm::Ed25519).unwrap();
        let authority = AccountId::new(signer.public_key().clone());
        let build_for = |network: NetworkId, label: &str| {
            TransactionBuilder::new(
                network,
                authority.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, label.to_owned())])
            .sign(signer.private_key())
        };
        let build = |label: &str| build_for(*local.network_id_ref(), label);
        let decode = decode_gated;
        let signed = build("equation fixture");
        let mut changed_signature = signed.clone();
        changed_signature.set_signature(build("other intent").signature().clone());
        let signed = decode(&signed);
        let changed = decode(&changed_signature);
        let ctx = Ed25519EvidenceContext::new(&local, &policy);
        assert!(lookup(&ctx, signed.signed()).is_none());
        assert_eq!(signed.signed().hash(), changed.signed().hash());
        assert_ne!(
            signed
                .prepared
                .identities_for_test(signed.signed())
                .stateless_cache_key,
            changed
                .prepared
                .identities_for_test(changed.signed())
                .stateless_cache_key
        );
        // Neither a policy without Ed25519 nor a transaction for another network issues evidence.
        assert!(
            signed
                .record_verified_ed25519(&local, &no_ed25519)
                .is_none()
        );
        let foreign_network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"another network"),
        ));
        let foreign = decode(&build_for(foreign_network, "equation fixture"));
        assert!(foreign.record_verified_ed25519(&local, &policy).is_none());
        assert!(lookup(&ctx, foreign.signed()).is_none());
        // A full queue can decline to retain a miss. The exact valid
        // equation must still be established before any batch can use it.
        let transient = signed.transient_ed25519_evidence(&local, &policy).unwrap();
        assert!(
            changed
                .transient_ed25519_evidence(&local, &policy)
                .is_none()
        );
        assert!(
            foreign
                .transient_ed25519_evidence(&local, &policy)
                .is_none()
        );
        assert!(
            signed
                .transient_ed25519_evidence(&local, &no_ed25519)
                .is_none()
        );
        assert!(lookup(&ctx, signed.signed()).is_none());
        // Only the valid envelope issues evidence; its signature-only variant verifies in full.
        assert!(signed.record_verified_ed25519(&local, &policy).is_some());
        assert!(changed.record_verified_ed25519(&local, &policy).is_none());
        assert!(lookup(&ctx, changed.signed()).is_none());
        // Work ahead of validation asks for the signature alone, under the same key.
        assert!(ctx.holds_signature(signed.signed()));
        assert!(!ctx.holds_signature(changed.signed()));
        assert!(!Ed25519EvidenceContext::new(&local, &other).holds_signature(signed.signed()));
        assert!(!Ed25519EvidenceContext::new(&remote, &policy).holds_signature(signed.signed()));
        let (single, proof) = lookup(&ctx, signed.signed()).unwrap();
        assert_eq!(transient, proof);
        assert_eq!(
            signed.transient_ed25519_evidence(&local, &policy),
            Some(proof)
        );
        assert_eq!(lookup(&ctx, signed.signed()).unwrap().1, proof);
        let single = single
            .derived_identities()
            .expect("a record carries its identities");
        assert_eq!(
            single.stateless_cache_key,
            StatelessValidationCacheKey::new(signed.signed())
        );
        // Recording the same envelope again returns the retained proof.
        assert_eq!(signed.record_verified_ed25519(&local, &policy), Some(proof));
        // The same signature over another payload, or with a multisig bundle, is a miss.
        let mut other_payload = build("different payload with same signature");
        other_payload.set_signature(signed.signed().signature().clone());
        assert!(lookup(&ctx, &other_payload).is_none());
        let mut bundled = signed.signed().clone();
        bundled.set_multisig_signatures(
            iroha_data_model::transaction::signed::MultisigSignatures::new(Vec::new()),
        );
        assert_eq!(bundled.hash_as_entrypoint(), single.entrypoint_hash);
        assert_ne!(
            StatelessValidationCacheKey::new(&bundled),
            single.stateless_cache_key
        );
        assert!(lookup(&ctx, &bundled).is_none());
        // Other committed policy, other State allocation and active accounting all miss.
        assert!(
            lookup(
                &Ed25519EvidenceContext::new(&local, &other),
                signed.signed()
            )
            .is_none()
        );
        assert!(
            lookup(
                &Ed25519EvidenceContext::new(&remote, &policy),
                signed.signed()
            )
            .is_none()
        );
        assert!(norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(1024, 1024, 1024, 1024, 16),
            || lookup(&ctx, signed.signed()).is_none(),
        ));
        // Under an encode-work scope the block gate itself counts the length under the
        // caller's budget; the owner and its proof are made before the scope, as the gate
        // made them, so only the lookup runs under it.
        let owner = PreparedSigned::frame(signed.signed());
        let inputs_checked = BlockInputsChecked::for_test(vec![signed.signed()]);
        norito::core::with_bounded_encode_work(
            norito::core::EncodeWorkLimits {
                max_frame_bytes: 128,
                max_byte_visits: 128,
                max_operations: 32,
                max_depth: 8,
            },
            || {
                assert!(ctx.get_single(&owner, &inputs_checked).is_none());
                Ok(())
            },
        )
        .unwrap();
        // The positive control on the same owner and proof, outside the scope.
        assert!(ctx.get_single(&owner, &inputs_checked).is_some());
        let cold = AcceptedTransaction::prepare_signed_metadata(signed.signed());
        assert_same_metadata(
            &lookup(&ctx, signed.signed()).unwrap().0,
            &cold,
            signed.signed(),
        );
    }

    /// A warm record for A cannot even be consulted under a block proof for B. Call the
    /// evidence reader directly so no other proof check can cause the expected miss.
    #[test]
    fn evidence_lookup_requires_the_owners_own_block_proof() {
        use crate::tx::admission_work::Watch;
        use core::time::Duration;
        use iroha_data_model::transaction::signed::identity_probe;
        let state = make_state();
        let _cache = isolate_ed25519_evidence();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let signer = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let authority = AccountId::new(signer.public_key().clone());
        let now = Duration::from_millis(2_001);
        let sign = |label: &str| {
            TransactionBuilder::new_with_time_source(
                *state.network_id_ref(),
                authority.clone(),
                &iroha_primitives::time::TimeSource::new_fixed(now),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, label.to_owned())])
            .sign(signer.private_key())
        };
        let a = sign("first");
        let b = sign("other");
        let recorded = decode_gated(&a)
            .record_verified_ed25519(&state, &policy)
            .expect("a real equation for A");
        let ctx = Ed25519EvidenceContext::new(&state, &policy);
        let gate = |tx| {
            BlockInputsChecked::gate(
                vec![tx],
                state.network_id_ref(),
                Duration::ZERO,
                iroha_data_model::parameter::TransactionParameters::default(),
                &policy,
                now,
                None,
            )
        };
        let foreign = gate(&b);
        let own = gate(&a);
        assert!(foreign.covers(&b) && !foreign.covers(&a) && own.covers(&a));
        let owner = PreparedSigned::frame(&a);
        let work = Watch::new(&authority);
        let raw = identity_probe::Watch::new(&authority);
        assert!(ctx.get_single(&owner, &foreign).is_none());
        assert_eq!(work.work().evidence_lookups, 0);
        assert_eq!(raw.hashes(), 0);
        let (_, hit) = ctx.get_single(&owner, &own).expect("A under its own proof");
        assert_eq!(hit, recorded);
        assert_eq!(work.work().evidence_lookups, 1);
        assert!(raw.hashes() > 0);
    }

    /// A gossip record binds the candidate its proof was made for, and only it
    /// (`specs/account_id_commitment.md` section 9.4, D1): another candidate's proof records
    /// that candidate and derives nothing for this one, a bare proof records nothing, and a key
    /// decoded for another witness is never recorded.
    #[test]
    fn gossip_issuer_records_only_the_candidate_its_proof_was_made_for() {
        let state = make_state();
        let _cache = isolate_ed25519_evidence();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let signer = KeyPair::try_from_seed(vec![0x67; 32], Algorithm::Ed25519).unwrap();
        let build = |label: &str| {
            TransactionBuilder::new_with_time_source(
                *state.network_id_ref(),
                AccountId::new(signer.public_key().clone()),
                &iroha_primitives::time::TimeSource::new_fixed(core::time::Duration::from_millis(
                    2_001,
                )),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, label.to_owned())])
            .sign(signer.private_key())
        };
        let gossip = |signed: &SignedTransaction| {
            let entrypoint = TransactionEntrypoint::External(signed.clone());
            let bytes = Arc::new(norito::encode_canonical(&entrypoint).unwrap());
            AcceptedTransaction::prepare_gossip_signed_metadata(signed, bytes)
        };
        let signed = build("gossip equation fixture");
        let other = build("another gossip input");
        let prepared = gossip(&signed);
        let foreign = gossip(&other);
        let ctx = Ed25519EvidenceContext::new(&state, &policy);
        let gate = crate::tx::BatchGate {
            expected_network_id: state.network_id_ref(),
            max_clock_drift: core::time::Duration::ZERO,
            limits: iroha_data_model::parameter::TransactionParameters::default(),
            admission_policy: Some(&policy),
            now: signed.creation_time(),
        };

        // A bare proof retains nothing and records nothing.
        let bare = gate.check(crate::tx::Candidate::bare(&signed)).unwrap();
        assert!(bare.single_ed25519_key().is_some());
        assert!(bare.identities().is_none());
        assert!(
            bare.record_verified_gossip_ed25519(&state, &policy)
                .is_none()
        );
        assert!(lookup(&ctx, &signed).is_none());

        // B's proof records B's own metadata: A stays a miss and A's metadata underived.
        decode_key_after_checks(&other, &foreign)
            .unwrap()
            .record_verified_gossip_ed25519(&state, &policy)
            .expect("B's own proof records B");
        assert!(lookup(&ctx, &signed).is_none());
        assert!(prepared.derived_identities().is_none());
        assert!(prepared.single_ed25519_key.decoded_key().is_none());
        assert_same_metadata(
            &lookup(&ctx, &other).unwrap().0,
            &AcceptedTransaction::prepare_signed_metadata(&other),
            &other,
        );

        // A key retained for another witness is not this envelope's key: the proof decodes the
        // bound key for its checks and records nothing.
        let other_signer = KeyPair::try_from_seed(vec![0x68; 32], Algorithm::Ed25519).unwrap();
        let key = iroha_crypto::ed25519_parse_public_key(
            other_signer.public_key().try_to_bytes().unwrap().1,
        )
        .unwrap();
        let mut wrong_key = gossip(&signed);
        wrong_key.single_ed25519_key = crate::tx::PreparedEd25519Key::decoded(key);
        let checked_wrong = gate
            .check(crate::tx::Candidate::owned(&signed, &wrong_key))
            .unwrap();
        assert_ne!(checked_wrong.single_ed25519_key(), Some(key));
        assert!(
            checked_wrong
                .record_verified_gossip_ed25519(&state, &policy)
                .is_none()
        );
        assert!(lookup(&ctx, &signed).is_none());

        // An envelope its checks refuse has no proof and decodes no key.
        let mut bundled = signed.clone();
        bundled.set_multisig_signatures(
            iroha_data_model::transaction::signed::MultisigSignatures::new(Vec::new()),
        );
        let bundled_metadata = gossip(&bundled);
        assert!(decode_key_after_checks(&bundled, &bundled_metadata).is_none());
        assert!(bundled_metadata.single_ed25519_key.decoded_key().is_none());

        // The control: A's own proof records exactly A.
        let proof = decode_key_after_checks(&signed, &prepared)
            .unwrap()
            .record_verified_gossip_ed25519(&state, &policy)
            .expect("A's own proof records A");
        let (retained, retained_proof) = lookup(&ctx, &signed).unwrap();
        assert_eq!(proof, retained_proof);
        assert_same_metadata(
            &retained,
            &AcceptedTransaction::prepare_signed_metadata(&signed),
            &signed,
        );
    }

    #[test]
    fn evidence_for_one_witness_does_not_cover_a_copy_with_another() {
        let state = make_state();
        let _cache = isolate_ed25519_evidence();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let signer = KeyPair::try_from_seed(vec![0x69; 32], Algorithm::Ed25519).unwrap();
        let attacker = KeyPair::try_from_seed(vec![0x6a; 32], Algorithm::Ed25519).unwrap();
        let decode = decode_gated;
        let honest = decode(
            &TransactionBuilder::new(
                *state.network_id_ref(),
                AccountId::new(signer.public_key().clone()),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "witness fixture".to_owned())])
            .sign(signer.private_key()),
        );
        let proof = honest
            .record_verified_ed25519(&state, &policy)
            .expect("the honest envelope issues evidence");
        let ctx = Ed25519EvidenceContext::new(&state, &policy);
        assert_eq!(lookup(&ctx, honest.signed()).unwrap().1, proof);
        // The honest payload and signature with another key's witness: the intent hash and the
        // signature bytes match the record, the envelope does not.
        let mut copy =
            crate::unit_test_support::forged_witness_transaction(honest.signed(), &attacker);
        copy.set_signature(honest.signed().signature().clone());
        assert_eq!(
            copy.hash_as_entrypoint(),
            honest.signed().hash_as_entrypoint()
        );
        assert_ne!(
            StatelessValidationCacheKey::new(&copy),
            StatelessValidationCacheKey::new(honest.signed())
        );
        assert!(lookup(&ctx, &copy).is_none());
        // A witness of another length (a secp256k1 key) also changes the envelope length that
        // step L measures; the record must not lend it the honest length.
        let longer = KeyPair::try_from_seed(vec![0x6b; 32], Algorithm::Secp256k1).unwrap();
        let mut longer_copy =
            crate::unit_test_support::forged_witness_transaction(honest.signed(), &longer);
        longer_copy.set_signature(honest.signed().signature().clone());
        assert_ne!(
            AcceptedTransaction::signed_encoded_len(&longer_copy),
            AcceptedTransaction::signed_encoded_len(honest.signed())
        );
        assert!(lookup(&ctx, &longer_copy).is_none());
        // The forgery input itself, with the attacker's own valid signature, prepares no key and
        // issues no evidence.
        let forged = decode(&crate::unit_test_support::forged_witness_transaction(
            honest.signed(),
            &attacker,
        ));
        assert!(forged.prepared.single_ed25519_key.decoded_key().is_none());
        assert!(forged.record_verified_ed25519(&state, &policy).is_none());
        assert!(lookup(&ctx, forged.signed()).is_none());
        assert_eq!(lookup(&ctx, honest.signed()).unwrap().1, proof);
    }

    #[test]
    fn evidence_lookup_gives_the_cold_first_refusal_and_the_candidates_own_length() {
        // The honest payload and signature with another witness, once at the honest encoded
        // length and once longer, across a `max_tx_bytes` that admits exactly the honest
        // envelope: a block that prepares the copy from evidence refuses it as cold
        // preparation does (step W4, and step L first), and measures its own length.
        let state = make_state();
        let _cache = isolate_ed25519_evidence();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let signer = KeyPair::try_from_seed(vec![0x71; 32], Algorithm::Ed25519).unwrap();
        let honest = TransactionBuilder::new(
            *state.network_id_ref(),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "length fixture".to_owned())])
        .sign(signer.private_key());
        let defaults = iroha_data_model::parameter::TransactionParameters::default();
        let decoded =
            DecodedVersionedSignedTransaction::decode_versioned(&honest.encode_versioned())
                .unwrap();
        assert!(
            decoded
                .single_ed25519_batch_parts(
                    state.network_id_ref(),
                    core::time::Duration::ZERO,
                    defaults,
                    &policy,
                    &crate::tx::AdmissionTime::fixed_for_test(honest.creation_time()),
                )
                .is_some()
        );
        decoded
            .record_verified_ed25519(&state, &policy)
            .expect("the honest envelope issues evidence");
        let ctx = Ed25519EvidenceContext::new(&state, &policy);
        let honest_len = AcceptedTransaction::prepare_signed_metadata(&honest).encoded_len;
        let limits = iroha_data_model::parameter::TransactionParameters::with_max_signatures(
            defaults.max_signatures(),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            core::num::NonZeroU64::new(u64::try_from(honest_len).unwrap()).unwrap(),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        );
        let first_refusal = |tx: &SignedTransaction, prepared: &PreparedTransactionMetadata| {
            AcceptedTransaction::validate_with_now_and_prepared_metadata(
                crate::tx::Candidate::owned(tx, prepared),
                state.network_id_ref(),
                core::time::Duration::ZERO,
                limits,
                &policy,
                tx.creation_time(),
            )
        };
        let hit = lookup(&ctx, &honest).expect("the recorded envelope hits");
        assert_eq!(hit.0.encoded_len, honest_len);
        first_refusal(&honest, &hit.0).expect("the honest envelope fits exactly");
        let copy_with = |keys: &KeyPair| {
            let mut copy = crate::unit_test_support::forged_witness_transaction(&honest, keys);
            copy.set_signature(honest.signature().clone());
            copy
        };
        let same_length =
            copy_with(&KeyPair::try_from_seed(vec![0x72; 32], Algorithm::Ed25519).unwrap());
        let longer =
            copy_with(&KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Secp256k1).unwrap());
        for (copy, step) in [(&same_length, "W4"), (&longer, "L")] {
            let cold = AcceptedTransaction::prepare_signed_metadata(copy);
            assert_eq!(cold.encoded_len == honest_len, step == "W4", "{step}");
            assert!(
                lookup(&ctx, copy).is_none(),
                "{step}: another witness is a miss"
            );
            // A block prepares from evidence on a hit and in full on a miss.
            let warm = lookup(&ctx, copy).map_or_else(
                || AcceptedTransaction::prepare_signed_metadata(copy),
                |hit| hit.0,
            );
            assert_eq!(warm.encoded_len, cold.encoded_len, "{step}");
            let warm_refusal = first_refusal(copy, &warm).expect_err(step);
            let cold_refusal = first_refusal(copy, &cold).expect_err(step);
            assert_eq!(
                format!("{warm_refusal:?}"),
                format!("{cold_refusal:?}"),
                "{step}"
            );
            match step {
                "L" => assert!(
                    matches!(
                        warm_refusal,
                        crate::tx::AcceptTransactionFail::TransactionLimit(_)
                    ),
                    "{warm_refusal:?}"
                ),
                _ => assert!(
                    matches!(
                        &warm_refusal,
                        crate::tx::AcceptTransactionFail::SignatureVerification(failure)
                            if failure.code()
                                == crate::tx::SignatureRejectionCode::AuthorityWitnessMismatch
                    ),
                    "{warm_refusal:?}"
                ),
            }
        }
    }

    #[test]
    fn gossip_issuance_beyond_capacity_keeps_every_shard_bounded() {
        let state = make_state();
        let _cache = isolate_ed25519_evidence();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let signer = KeyPair::try_from_seed(vec![0x69; 32], Algorithm::Ed25519).unwrap();
        let authority = AccountId::new(signer.public_key().clone());
        let capacity = SHARDS * 2 * ENTRIES_PER_GENERATION;
        // More distinct gossip inputs than every shard's two generations hold together.
        let inputs = capacity + SHARDS * ENTRIES_PER_GENERATION / 4;
        // Each input exactly as gossip ingress prepares it from its canonical frame.
        let gossip_input = |index: usize| {
            let signed = TransactionBuilder::new(
                *state.network_id_ref(),
                authority.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("bound {index}"))])
            .sign(signer.private_key());
            let entrypoint = TransactionEntrypoint::External(signed.clone());
            let bytes = Arc::new(norito::encode_canonical(&entrypoint).unwrap());
            let prepared = AcceptedTransaction::prepare_gossip_signed_metadata(&signed, bytes);
            (signed, prepared)
        };
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let ctx = Ed25519EvidenceContext::new(&state, &policy);
        let mut last = None;
        // Inputs are built on helper threads in blocks; every record is issued on this thread,
        // which holds the isolation.
        for block_start in (0..inputs).step_by(4_096) {
            let block_end = (block_start + 4_096).min(inputs);
            let built: Vec<_> = std::thread::scope(|scope| {
                // Every helper is spawned before any is joined.
                let mut handles = Vec::with_capacity(workers);
                for worker in 0..workers {
                    handles.push(scope.spawn(move || {
                        (block_start + worker..block_end)
                            .step_by(workers)
                            .map(|index| (index, gossip_input(index)))
                            .collect::<Vec<_>>()
                    }));
                }
                let mut built: Vec<_> = handles
                    .into_iter()
                    .flat_map(|handle| handle.join().unwrap())
                    .collect();
                built.sort_unstable_by_key(|(index, _)| *index);
                built
            });
            for (_, (signed, prepared)) in built {
                assert!(
                    decode_key_after_checks(&signed, &prepared)
                        .unwrap()
                        .record_verified_gossip_ed25519(&state, &policy)
                        .is_some()
                );
                last = Some(signed);
            }
        }
        let mut held = 0;
        for shard in CACHE.iter() {
            let shard = shard.lock().unwrap();
            assert!(shard.len() <= 2 * ENTRIES_PER_GENERATION);
            held += shard.len();
        }
        assert!(
            held <= capacity && held < inputs,
            "{held} of {inputs} inputs held"
        );
        // The newest record is retained and still names exactly its envelope.
        let last = last.unwrap();
        let (retained, _) = lookup(&ctx, &last).unwrap();
        assert_same_metadata(
            &retained,
            &AcceptedTransaction::prepare_signed_metadata(&last),
            &last,
        );
    }

    #[test]
    fn shard_generations_retain_the_newest_entries_and_bound_memory() {
        let state = make_state();
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let signer = KeyPair::try_from_seed(vec![0x68; 32], Algorithm::Ed25519).unwrap();
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            AccountId::new(signer.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "shard fixture".to_owned())])
        .sign(signer.private_key());
        let prepared = AcceptedTransaction::prepare_signed_metadata(&signed)
            .with_decoded_key_for_test(&signed);
        let proof = prepared
            .single_ed25519_key
            .decoded_key()
            .unwrap()
            .verify_equation_for_evidence(
                prepared.identities_for_test(&signed).payload_hash.as_ref(),
                signed.signature().payload().payload(),
            )
            .unwrap();
        let record = Arc::new((prepared, proof));
        let ctx = Ed25519EvidenceContext::new(&state, &policy);
        let key = |index: usize| {
            let mut signature = [0; 64];
            signature[..8].copy_from_slice(&index.to_le_bytes());
            ctx.key(signature)
        };
        let mut shard = Shard::default();
        for index in 0..5 * ENTRIES_PER_GENERATION {
            shard.insert(key(index), Arc::clone(&record));
            assert!(shard.len() <= 2 * ENTRIES_PER_GENERATION);
            let newest = (index + 1).min(ENTRIES_PER_GENERATION);
            for back in 0..newest {
                assert!(shard.get(&key(index - back)).is_some(), "{index} {back}");
            }
        }
        // Re-inserting a present key never starts a generation.
        let before = shard.len();
        shard.insert(key(5 * ENTRIES_PER_GENERATION - 1), Arc::clone(&record));
        assert_eq!(shard.len(), before);
        shard.reset(Weak::new());
        assert_eq!(shard.len(), 0);
    }
}
