//! Certified replay for route-scoped, append-only private settlement pools.
use super::*;
use iroha_core_privacy::privacy_engines::{
    atomic_private_settlement::{
        AtomicPrivateSettlementReceivedNoteV1 as Note, atomic_private_settlement_program_id_v1,
    },
    ivm_private_note::{
        derive_ivm_private_recipient_id_v1, derive_note_authority_v1,
        ivm_private_recipient_public_key_v1,
    },
    proof_managed_accumulator::{
        append_proof_managed_commitments_v1, build_proof_managed_frontier_v1,
        private_settlement_funding_path_v1, validate_proof_managed_frontier_v1,
    },
};
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1,
        PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1, PrivateSettlementAuditNoteOpeningV1,
        PrivateSettlementDeltaV1, PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1,
        PrivateSettlementReceiptV1, VerifiedPrivateSettlementPoolCutV1,
    },
    privacy::{
        PRIVACY_MAX_INITIAL_POOL_COMMITMENTS_V1, PrivacyCommitmentV1, PrivacyNamespaceScopeV1,
        PrivacyNullifierV1, PrivacyPoolIdV1, PrivacyPoolProgramNamespaceV1, PrivacyRecipientIdV1,
        PrivacyRuntimeNamespaceV1, PrivacyRuntimeProtocolIdV1,
    },
    sumeragi_finality::VerifiedSumeragiBlock,
};
use std::collections::BTreeMap;

/// One authorized one-time address. Both secrets must match the same encrypted output.
/// The caller retains its own backup until the scan or settlement is durable.
pub struct PrivateSettlementReceiveKey<'a> {
    /// X25519 viewing secret.
    pub view: &'a [u8; 32],
    /// Private credential matching the output's spending authority.
    pub spending: &'a [u8; 32],
}

/// Public scan position and local count. The count is private wallet information.
/// A stored position by itself never authorizes a spend.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PrivateSettlementWalletCursor {
    /// Certified Global height through which this pool was processed.
    pub height: u64,
    /// Root epoch including the initial activation.
    pub epoch: u64,
    /// Total committed leaves, including inactive cover outputs.
    pub tree_size: u64,
    /// Locally held positive notes without an input exclusion, as of this position.
    pub spendable: usize,
}

impl std::fmt::Debug for PrivateSettlementWalletCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateSettlementWalletCursor")
            .field("height", &self.height)
            .field("epoch", &self.epoch)
            .field("tree_size", &self.tree_size)
            .finish_non_exhaustive()
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::private_settlement::WalletPoolV1")]
pub(super) struct Pool {
    network: NetworkId,
    height: u64,
    context: Hash,
    frontier: PrivateSettlementPoolStateV1,
    notes: Vec<EncryptedNote>,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::private_settlement::WalletNoteV1")]
struct EncryptedNote {
    id: Hash,
    ciphertext: Vec<u8>,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::private_settlement::WalletOutputKeysV1")]
pub(super) struct Watch {
    pub(super) reservation: Digest32,
    ciphertext: Vec<u8>,
}

fn namespace(pool_id: PrivacyPoolIdV1) -> Result<PrivacyRuntimeNamespaceV1, Error> {
    Ok(PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id,
            program_id: atomic_private_settlement_program_id_v1()
                .map_err(AtomicPrivateSettlementPreparationErrorV1::from)?,
        }),
    ))
}

fn check_tip(
    cut: &VerifiedPrivateSettlementPoolCutV1<'_>,
    tip: &VerifiedSumeragiBlock,
) -> Result<(), Error> {
    if tip.root_scope() != SumeragiRootScope::Global
        || tip.commitment().schedule.current.network_id != cut.network()
        || tip.height() != cut.height()
        || tip.context_id() != cut.context_id()
        || cut.pool().version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
        || cut.governance().validate_public_lineage().is_err()
    {
        return Err(Error::IncompleteHistory);
    }
    Ok(())
}

type Keys = BTreeMap<PrivacyRecipientIdV1, Zeroizing<[[u8; 32]; 2]>>;

fn receive_keys(keys: &[PrivateSettlementReceiveKey<'_>]) -> Result<Keys, Error> {
    let mut found = Keys::new();
    for key in keys {
        let view = ivm_private_recipient_public_key_v1(key.view).map_err(|_| Error::Binding)?;
        let id = derive_ivm_private_recipient_id_v1(view).map_err(|_| Error::Binding)?;
        if found
            .insert(id, Zeroizing::new([*key.view, *key.spending]))
            .is_some()
        {
            return Err(Error::Binding);
        }
    }
    Ok(found)
}

impl Pool {
    fn matches(&self, network: NetworkId, key: PrivateSettlementPoolKeyV1) -> bool {
        self.network == network
            && self.frontier.route == key.route
            && self.frontier.pool_id == key.pool_id
    }

    fn cursor(&self, reservations: &[Reservation]) -> PrivateSettlementWalletCursor {
        let excluded = reservations
            .iter()
            .flat_map(|r| &r.input_ids)
            .collect::<BTreeSet<_>>();
        PrivateSettlementWalletCursor {
            height: self.height,
            epoch: self.frontier.epoch,
            tree_size: self.frontier.tree_size,
            spendable: self
                .notes
                .iter()
                .filter(|note| !excluded.contains(&note.id))
                .count(),
        }
    }

    fn activate(
        cut: &VerifiedPrivateSettlementPoolCutV1<'_>,
        funding: &[PrivacyCommitmentV1],
    ) -> Result<Self, Error> {
        if funding.is_empty()
            || funding.len() > PRIVACY_MAX_INITIAL_POOL_COMMITMENTS_V1
            || funding.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(Error::IncompleteHistory);
        }
        let key = cut.key();
        let start = build_proof_managed_frontier_v1(namespace(key.pool_id)?, funding)
            .map_err(|_| Error::IncompleteHistory)?;
        Ok(Self {
            network: cut.network(),
            height: 0,
            context: cut.context_id(),
            frontier: PrivateSettlementPoolStateV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                pool_id: key.pool_id,
                route: key.route,
                restricted_pool_policy_digest: cut.governance().governance_digest,
                epoch: 1,
                tree_size: start.tree_size,
                leaf: start.leaf,
                ommers: start.ommers,
                root: start.root,
            },
            notes: Vec::new(),
        })
    }

    fn note_aad(&self, id: Hash) -> Result<Vec<u8>, Error> {
        Ok(norito::encode_canonical(&(
            "iroha:private-settlement:wallet-note:v1",
            self.network,
            self.frontier.route,
            self.frontier.pool_id,
            self.frontier.epoch,
            self.frontier.root,
            id,
        ))?)
    }

    fn open_note(
        &self,
        wallet: &FilePrivateSettlementWallet,
        encrypted: &EncryptedNote,
    ) -> Result<Note, Error> {
        let bytes = Zeroizing::new(
            wallet
                .cipher
                .decrypt_easy(&self.note_aad(encrypted.id)?, &encrypted.ciphertext)
                .map_err(|_| Error::Binding)?,
        );
        let note = Note::decode_secret(bytes)?;
        if note.input_id()? != encrypted.id {
            return Err(Error::Binding);
        }
        note.verify_membership(
            self.network,
            self.frontier.pool_id,
            self.frontier.tree_size,
            self.frontier.root,
        )?;
        Ok(note)
    }

    fn seal(
        &mut self,
        wallet: &FilePrivateSettlementWallet,
        notes: Vec<Note>,
    ) -> Result<(), Error> {
        self.notes.clear();
        let mut total = 0;
        for note in notes {
            note.verify_membership(
                self.network,
                self.frontier.pool_id,
                self.frontier.tree_size,
                self.frontier.root,
            )?;
            let id = note.input_id()?;
            let bytes = note.encode_secret()?;
            total += bytes.len() + AEAD_OVERHEAD;
            if total > wallet.maximum {
                return Err(Error::Capacity);
            }
            let ciphertext = wallet
                .cipher
                .encrypt_easy(&self.note_aad(id)?, &bytes)
                .map_err(Error::Encryption)?;
            self.notes.push(EncryptedNote { id, ciphertext });
        }
        Ok(())
    }
    // Every new leaf changes one sibling of each prior live note. Apply the
    // same native append as the validator, including for unowned and zero slots.
    fn advance(
        &mut self,
        delta: &PrivateSettlementDeltaV1,
        notes: &mut Vec<Note>,
        keys: &mut Keys,
    ) -> Result<(), Error> {
        let pool = &mut self.frontier;
        if pool.route != delta.route
            || pool.pool_id != delta.pool_id
            || pool.root != delta.old_root
            || pool.epoch != delta.old_epoch
            || pool.epoch.checked_add(1) != Some(delta.new_epoch)
            || delta.encrypted_outputs.len() != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
            || delta.output_commitments.len() != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
        {
            return Err(Error::IncompleteHistory);
        }
        notes.retain(|note| !delta.nullifiers.contains(&note.nullifier()));
        let ns = namespace(pool.pool_id)?;
        for (&commitment, output) in delta
            .output_commitments
            .iter()
            .zip(&delta.encrypted_outputs)
        {
            if output.commitment != commitment {
                return Err(Error::IncompleteHistory);
            }
            let path = private_settlement_funding_path_v1(
                ns,
                pool.tree_size,
                pool.leaf,
                &pool.ommers,
                pool.root,
                commitment,
            )
            .map_err(|_| Error::IncompleteHistory)?;
            for note in notes.iter_mut() {
                note.update_prior_path(&path)?;
            }
            if let Some(pair) = keys.remove(&output.recipient)
                && let Some(note) = Note::decrypt(
                    self.network,
                    pool.pool_id,
                    output,
                    &pair[0],
                    &pair[1],
                    &path,
                )?
            {
                notes.push(note);
            }
            let next = append_proof_managed_commitments_v1(
                ns,
                pool.tree_size,
                pool.leaf,
                &pool.ommers,
                pool.root,
                &[commitment],
            )
            .map_err(|_| Error::IncompleteHistory)?;
            pool.tree_size = next.tree_size;
            pool.leaf = next.leaf;
            pool.ommers = next.ommers;
            pool.root = next.root;
        }
        if pool.root != delta.new_root {
            return Err(Error::IncompleteHistory);
        }
        pool.epoch = delta.new_epoch;
        Ok(())
    }
}

impl FilePrivateSettlementWallet {
    /// Read the last durable position for a single network and pool.
    /// # Errors
    /// Contended lock, failed authentication, malformed state or filesystem refusal.
    pub fn pool_cursor(
        &self,
        network: NetworkId,
        key: PrivateSettlementPoolKeyV1,
    ) -> Result<Option<PrivateSettlementWalletCursor>, Error> {
        let _lock = self.writer()?;
        let (state, _) = self.load()?;
        Ok(state
            .pools
            .iter()
            .find(|p| p.matches(network, key))
            .map(|p| p.cursor(&state.inputs.reservations)))
    }

    /// Replay all pool receipts since the last verified checkpoint. On first use provide
    /// the canonical sorted activation commitments. Thereafter supply an empty funding slice.
    /// Provide one key pair per expected local output in this suffix. Unmatched, duplicate
    /// and incorrect keys abort the scan. A matched cover contributes no spendable note.
    ///
    /// Independently select the current certified Global tip, especially after restoring
    /// a backup. The encrypted store cannot detect rollback of both it and its trust source.
    /// A scan never releases a reservation or replaces a pending authorization.
    /// # Errors
    /// Incomplete or stale history, different tip, unauthenticated receipt, wrong keys,
    /// custody or capacity failure. Publication is one encrypted atomic replacement.
    pub fn scan_pool(
        &self,
        cut: &VerifiedPrivateSettlementPoolCutV1<'_>,
        tip: &VerifiedSumeragiBlock,
        funding: &[PrivacyCommitmentV1],
        receipts: &[PrivateSettlementReceiptV1],
        keys: &[PrivateSettlementReceiveKey<'_>],
    ) -> Result<PrivateSettlementWalletCursor, Error> {
        check_tip(cut, tip)?;
        if keys.len()
            > receipts
                .len()
                .saturating_mul(PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1)
        {
            return Err(Error::IncompleteHistory);
        }
        let mut bytes = 0usize;
        for receipt in receipts {
            let size = norito::canonical_frame_len(receipt)?;
            bytes = bytes.checked_add(size).ok_or(Error::Capacity)?;
            if size > PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1
                || bytes > MAX_PRIVATE_SETTLEMENT_WALLET_BYTES
            {
                return Err(Error::Capacity);
            }
        }
        let lock = self.writer()?;
        let (mut state, exists) = self.load()?;
        let pool = if let Some(pool) = state
            .pools
            .iter_mut()
            .find(|p| p.matches(cut.network(), cut.key()))
        {
            if !funding.is_empty()
                || cut.height() < pool.height
                || (cut.height() == pool.height && cut.context_id() != pool.context)
            {
                return Err(Error::IncompleteHistory);
            }
            pool
        } else {
            state.pools.push(Pool::activate(cut, funding)?);
            state.pools.last_mut().ok_or(Error::IncompleteHistory)?
        };
        if cut.pool().epoch.checked_sub(pool.frontier.epoch) != Some(receipts.len() as u64) {
            return Err(Error::IncompleteHistory);
        }
        let mut keys = receive_keys(keys)?;
        let mut notes = pool
            .notes
            .iter()
            .map(|n| pool.open_note(self, n))
            .collect::<Result<Vec<_>, _>>()?;
        let mut height = pool.height;
        for receipt in receipts {
            if receipt.finalized_height <= pool.height || receipt.finalized_height < height {
                return Err(Error::IncompleteHistory);
            }
            let delta = cut
                .verify_receipt(receipt)
                .map_err(|_| Error::IncompleteHistory)?;
            // A watched original must publish its new openings and consumed
            // exclusions together through the SDK's verified cleanup path.
            let id = reservation_id(&receipt.manifest.proof_intent(), delta.leg_ordinal)?;
            if state.watches.iter().any(|w| w.reservation == id) {
                return Err(Error::IncompleteHistory);
            }
            height = receipt.finalized_height;
            pool.advance(delta, &mut notes, &mut keys)?;
        }
        if !keys.is_empty() {
            return Err(Error::Binding);
        }
        // Policy rotation rebinds a pool without changing any tree field.
        pool.frontier.restricted_pool_policy_digest = cut.governance().governance_digest;
        if &pool.frontier != cut.pool() {
            return Err(Error::IncompleteHistory);
        }
        for note in &notes {
            cut.verify_nullifier_absent(note.nullifier())
                .map_err(|_| Error::IncompleteHistory)?;
        }
        if cut.height() != pool.height || !receipts.is_empty() {
            pool.height = cut.height();
            pool.context = cut.context_id();
            pool.seal(self, notes)?;
            let cursor = pool.cursor(&state.inputs.reservations);
            self.publish(&lock, exists, &state)?;
            Ok(cursor)
        } else {
            Ok(pool.cursor(&state.inputs.reservations))
        }
    }

    /// Select a positive opening at the independently chosen current tip. The callback
    /// signs the wallet-derived input openings and supplies new output authorizations.
    /// It receives neither a membership path nor a spending credential. Reservation and
    /// selection share the writer lock. Do not call back into the wallet while signing.
    /// # Errors
    /// Stale checkpoint, missing, spent or reserved input, invalid opening or signatures,
    /// controller refusal or custody failure.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_received(
        &self,
        cut: &VerifiedPrivateSettlementPoolCutV1<'_>,
        tip: &VerifiedSumeragiBlock,
        commitment: PrivacyCommitmentV1,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        terms: &PrivateSettlementBusinessTerms,
        opening: PrivateSettlementRestrictedOpening,
        sign: impl FnOnce(
            Vec<PrivateSettlementAuditNoteOpeningV1>,
            [PrivacyNullifierV1; 2],
        ) -> eyre::Result<PrivateSettlementAuditPlaintextV1>,
    ) -> Result<(), Error> {
        check_tip(cut, tip)?;
        let lock = self.writer()?;
        let (mut state, exists) = self.load()?;
        let pool = state
            .pools
            .iter()
            .find(|p| p.matches(cut.network(), cut.key()))
            .ok_or(Error::IncompleteHistory)?;
        if pool.height != cut.height()
            || pool.context != cut.context_id()
            || &pool.frontier != cut.pool()
        {
            return Err(Error::IncompleteHistory);
        }
        check_opening(intent, ordinal, terms, &opening)?;
        if intent.network_id != cut.network()
            || intent.authority_context_height != cut.height()
            || opening.governance.governance_digest != cut.governance().governance_digest
        {
            return Err(Error::Binding);
        }
        let id = reservation_id(intent, ordinal)?;
        let input = Note::input_id_for(cut.network(), cut.key().pool_id, commitment)?;
        let reservations = &state.inputs.reservations;
        let original = reservations
            .binary_search_by_key(&id, |r| r.id)
            .ok()
            .map(|index| &reservations[index]);
        if let Some(original) = original {
            // Terminal markers can outlive every input exclusion. Never invoke
            // the controller for a closed intent or to replace a staged leg.
            if original.pending.is_none() {
                return Err(terminal_error(original));
            }
            if original.input_ids.as_slice() != [input] {
                return Err(Error::Binding);
            }
        } else if reservations.iter().any(|r| r.input_ids.contains(&input)) {
            return Err(Error::InputReserved);
        }
        let encrypted = pool
            .notes
            .iter()
            .find(|n| n.id == input)
            .ok_or(Error::Missing)?;
        let note = pool.open_note(self, encrypted)?;
        if note.commitment() != commitment
            || terms.amount == 0
            || terms.memo.len() > PRIVATE_SETTLEMENT_MAX_AUDIT_MEMO_BYTES_V1
            || (ordinal == intent.reimbursement_leg_ordinal) != (terms.reimbursement != 0)
            || terms
                .amount
                .checked_add(terms.reimbursement)
                .is_none_or(|cost| cost > note.value())
        {
            return Err(Error::Binding);
        }
        let unspent = |nullifiers: [PrivacyNullifierV1; 2]| {
            for nullifier in nullifiers {
                cut.verify_nullifier_absent(nullifier)
                    .map_err(|_| Error::Consumed)?;
            }
            Ok(())
        };
        if let Some(original) = original {
            let (_, inspection) = self.reopen(original, intent, ordinal, terms)?;
            return unspent(inspection.nullifiers);
        }
        let authorized = note.authorize::<Error>(intent, ordinal, |inputs, nullifiers| {
            unspent(nullifiers)?;
            sign(inputs, nullifiers).map_err(|_| Error::Binding)
        })?;
        if self.stage(&mut state, intent, ordinal, terms, &opening, &authorized)? {
            self.publish(&lock, exists, &state)?;
        }
        Ok(())
    }

    /// Bind local output credentials to a staged leg before handing it to the prover.
    /// On settlement they are replaced by the verified positive openings in the same
    /// publication as consumption. Abort and withdrawal erase them with the reservation.
    /// # Errors
    /// Missing pool checkpoint, late registration, changed or foreign key, or storage refusal.
    pub fn watch_outputs(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        ordinal: u8,
        keys: &[PrivateSettlementReceiveKey<'_>],
    ) -> Result<(), Error> {
        if keys.is_empty() || keys.len() > PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 {
            return Err(Error::Binding);
        }
        let id = reservation_id(intent, ordinal)?;
        let lock = self.writer()?;
        let (mut state, exists) = self.load()?;
        let row = state
            .inputs
            .reservations
            .iter()
            .find(|r| r.id == id)
            .ok_or(Error::Missing)?;
        let (leg, _) = self.authorized(row, intent, ordinal)?;
        let plain = leg.plaintext();
        let key = PrivateSettlementPoolKeyV1 {
            route: plain.route,
            pool_id: plain.pool_id,
        };
        if !state.pools.iter().any(|p| {
            p.matches(intent.network_id, key) && p.height == intent.authority_context_height
        }) {
            return Err(Error::IncompleteHistory);
        }
        let keys = receive_keys(keys)?;
        for (recipient, pair) in &keys {
            let authority = derive_note_authority_v1(&pair[1]).map_err(|_| Error::Binding)?;
            if !plain.outputs.iter().any(|out| {
                derive_ivm_private_recipient_id_v1(out.recipient_view_key)
                    .ok()
                    .as_ref()
                    == Some(recipient)
                    && out.note.spending_authority == authority
            }) {
                return Err(Error::Binding);
            }
        }
        // Canonical recipient order inside the original-bound AEAD. The index
        // decoder only ever handles the inner ciphertext.
        let pairs = Zeroizing::new(keys.values().map(|pair| **pair).collect::<Vec<_>>());
        let bytes = Zeroizing::new(norito::encode_canonical(&*pairs)?);
        if let Some(watch) = state.watches.iter().find(|w| w.reservation == id) {
            if *self.decrypt(row, "outputs", &watch.ciphertext)? != *bytes {
                return Err(Error::Binding);
            }
            return Ok(());
        }
        if row.round.is_some() {
            return Err(Error::Binding);
        }
        state.watches.push(Watch {
            reservation: id,
            ciphertext: self.encrypt(row, "outputs", &bytes)?,
        });
        self.publish(&lock, exists, &state)
    }

    fn watched(&self, row: &Reservation, watch: &Watch) -> Result<Keys, Error> {
        let bytes = self.decrypt(row, "outputs", &watch.ciphertext)?;
        let pairs: Zeroizing<Vec<[[u8; 32]; 2]>> =
            Zeroizing::new(norito::decode_canonical_with_limits(
                &bytes,
                norito::canonical_decode_limits(bytes.len()),
            )?);
        if pairs.is_empty() || pairs.len() > PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 {
            return Err(Error::Binding);
        }
        let keys = pairs
            .iter()
            .map(|pair| PrivateSettlementReceiveKey {
                view: &pair[0],
                spending: &pair[1],
            })
            .collect::<Vec<_>>();
        receive_keys(&keys)
    }

    // The SDK has authenticated the original Finalize instruction, its exact
    // public deltas and successful Global execution. Extend only a matching
    // verified predecessor. A gap leaves the original outcome pending cleanup.
    pub(super) fn reconcile_pool(
        &self,
        state: &mut State,
        position: usize,
        receipt: &VerifiedPrivateSettlementReceipt,
        delta: &PrivateSettlementDeltaV1,
    ) -> Result<(), Error> {
        let row = &state.inputs.reservations[position];
        let actual = receipt.receipt();
        let key = PrivateSettlementPoolKeyV1 {
            route: delta.route,
            pool_id: delta.pool_id,
        };
        let watch = state.watches.iter().find(|w| w.reservation == row.id);
        let Some(pool) = state
            .pools
            .iter_mut()
            .find(|p| p.matches(actual.manifest.network_id, key))
        else {
            return if watch.is_some() {
                Err(Error::IncompleteHistory)
            } else {
                Ok(())
            };
        };
        if pool.height >= actual.finalized_height {
            // An independent replay may have scanned this exact original already.
            if watch.is_some()
                || pool.frontier.epoch < delta.new_epoch
                || (pool.frontier.epoch == delta.new_epoch && pool.frontier.root != delta.new_root)
                || (pool.height == actual.finalized_height && pool.context != receipt.context_id())
            {
                return Err(Error::IncompleteHistory);
            }
            return Ok(());
        }
        let mut keys = watch
            .map(|w| self.watched(row, w))
            .transpose()?
            .unwrap_or_default();
        let mut notes = pool
            .notes
            .iter()
            .map(|n| pool.open_note(self, n))
            .collect::<Result<Vec<_>, _>>()?;
        pool.advance(delta, &mut notes, &mut keys)?;
        if !keys.is_empty() {
            return Err(Error::Binding);
        }
        pool.height = actual.finalized_height;
        pool.context = receipt.context_id();
        pool.seal(self, notes)?;
        state.watches.retain(|w| w.reservation != row.id);
        Ok(())
    }
}

impl State {
    pub(super) fn validate_pools(&self) -> Result<(), Error> {
        let mut pools = BTreeSet::new();
        let mut notes = BTreeSet::new();
        for pool in &self.pools {
            let p = &pool.frontier;
            if !pools.insert((pool.network, p.route, p.pool_id))
                || pool.height < 2
                || p.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
                || p.epoch == 0
                || p.tree_size == 0
                || validate_proof_managed_frontier_v1(
                    namespace(p.pool_id)?,
                    p.tree_size,
                    p.leaf,
                    &p.ommers,
                    p.root,
                )
                .is_err()
            {
                return Err(Error::Binding);
            }
            for note in &pool.notes {
                if !notes.insert(note.id)
                    || !(AEAD_OVERHEAD
                        ..=ATOMIC_PRIVATE_SETTLEMENT_RESERVATION_MAX_BYTES_V1 + AEAD_OVERHEAD)
                        .contains(&note.ciphertext.len())
                {
                    return Err(Error::Binding);
                }
            }
        }
        let mut watches = BTreeSet::new();
        for watch in &self.watches {
            if !watches.insert(watch.reservation)
                || !(AEAD_OVERHEAD..=OPENING_MAX_BYTES + AEAD_OVERHEAD)
                    .contains(&watch.ciphertext.len())
                || self
                    .inputs
                    .reservations
                    .binary_search_by_key(&watch.reservation, |r| r.id)
                    .ok()
                    .is_none_or(|i| self.inputs.reservations[i].pending.is_none())
            {
                return Err(Error::Binding);
            }
        }
        Ok(())
    }
}
