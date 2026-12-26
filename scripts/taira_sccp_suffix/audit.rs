//! Offline observations over the same pinned stream. Compiled by rules.py.
//! No file or network access and no production policy or admission changes.
use super::*;
use crate::light_client::state::set_prune_due;
use crate::light_client::{
    SccpLcDeltaV1, SccpLcInitialStateV1, SccpLcPurgeV1, SccpVerifiedProofV1, advance_work,
    prepared::{PreparedLcFrameV1, SccpLcAttemptErrorV1},
    proof_work,
    state::{SccpLcMemoryStateV1, SccpLcSupersessionV1, admitted::SccpLcDeltaReadV1},
    ton::{TonMasterchainAnchorV1, TonSignedBlockV1},
};
use crate::ton_native::{TonNativeSourceError, ton_validator_node_id_short_v1};
use iroha_allocation::AllocationBudget;
use iroha_data_model::sccp::governance::SccpInitializeLightClientActionV1;
use iroha_data_model::sumeragi_finality::KeyedStateRowsV1;

// Fixed H22416 state commitment from the independent NPoS continuation.
const EXECUTED: &str = "dcaed560b720f49f32c426812f0f88ab644e81f22104bb7bd5142a3fb91e46f9";
const HEADER: &str = "00a7e0718e9e806779310d3d4457d75b3b384ccd307df29246102b67804fc5bb";
const SCHEMA: &str = "98ffd4857dce82ba4ee9b6b9e5e4a36c9c56a0910e4a745032b7bb4ac6dd6092";

#[derive(Default, norito::derive::JsonSerialize)]
pub(super) struct Audit {
    set_inventory_sha256: String,
    snapshot_value_inventory_sha256: String,
    snapshot_entry_inventory_sha256: String,
    client_key_hex: String,
    sample_rows: Vec<Sample>,
    superseded_rows: usize,
    witnessed_rows: usize,
    witness_negative_checks: usize,
    executed_root: Option<String>,
    witness_sha256: Option<String>,
    prepared_bootstrap_stale: bool,
    prepared_advance_frames_stale: usize,
    prepared_inbound_verified: bool,
    prepared_set_frames: usize,
    accepted_delta_batches: usize,
    duplicate_guard_no_ops: usize,
    inbound_v1_signer_margin_ms: u64,
    inbound_masterchain_signatures: u32,
    inbound_shard_blocks: usize,
    inbound_uses_backlink: bool,
    minimum_signed_weight_ppm: Option<u64>,
    ordinary_blocks: usize,
    simplex_blocks: usize,
    new_unlock_windows: usize,
    unchanged_unlock_windows: usize,
    headers_before_config_start: usize,
    headers_at_or_after_config_end: usize,
    latest_header_ms_past_config_end: u64,
    max_ms_from_signed_block_to_taira: u64,
    structured_controls: Vec<String>,
    header_post_state_identity_checks: usize,
    config_29_openings: usize,
    vertical_sequences: Vec<u32>,
    election_words: Vec<Vec<u32>>,
    catchain_words: Vec<Vec<u32>>,
}

// Per-frame bounded diagnostics. These are local test resource limits.
fn budget() -> AllocationBudget {
    AllocationBudget::new(64 << 20)
}

fn stale<T>(result: Result<T, SccpLcAttemptErrorV1>, id: u64, when: u64) -> Check<()> {
    require(matches!(result, Err(SccpLcAttemptErrorV1::Protocol(
        SccpLcError::StaleSigningSet { set_id, stale_from_ms }
    )) if set_id == id && stale_from_ms == when))
}

// A second storage model applies the recorded acceptances with the
// maintained native delta semantics. It never consumes a failed V1 delta.
#[derive(Default)]
pub(super) struct Storage(SccpLcMemoryStateV1);

impl Storage {
    fn compare(&self, view: &View, client: &SccpLightClientV1) -> Check<()> {
        require(
            self.0.light_client(TON) == Some(*client)
                && self.0.set_count(TON) == view.sets.len()
                && self.0.checkpoint_count(TON) == 0
                && view
                    .sets
                    .iter()
                    .all(|(&id, row)| self.0.consensus_set(TON, id) == Some(row.into())),
        )
    }

    pub(super) fn install(view: &View, client: SccpLightClientV1) -> Check<Self> {
        let mut storage = Self::default();
        require(view.sets.len() == 1 && view.sets.contains_key(&client.head.latest_set_id))?;
        storage.0.install(
            TON,
            &SccpLcInitialStateV1 {
                light_client: client,
                purge: SccpLcPurgeV1::DiscardUnvetted,
                sets: view.sets.values().cloned().collect(),
                superseded_sets: Vec::new(),
                checkpoints: Vec::new(),
            },
        );
        storage.compare(view, &client)?;
        Ok(storage)
    }

    pub(super) fn apply(
        &mut self,
        audit: &mut Audit,
        view: &View,
        client: &SccpLightClientV1,
        now: u64,
        rejected: bool,
    ) -> Check<()> {
        let before = self.0.light_client(TON).ok_or(())?;
        require(view.client == Some(before) && before.head.last_progress_taira_ms <= now)?;
        if rejected {
            audit.duplicate_guard_no_ops += 1;
            return self.compare(view, client);
        }
        let mut head = before.head;
        let mut delta = SccpLcDeltaV1::default();
        for (&id, row) in view.sets.range((before.head.latest_set_id + 1)..) {
            let at = view
                .sets
                .get(&head.latest_set_id)
                .and_then(|prior| prior.superseded_at_source_ms)
                .ok_or(())?;
            let epoch = view.epoch(u32::try_from(id).map_err(|_| ())?)?;
            require(
                at >= head.latest_finalized.source_time_ms
                    && self.0.consensus_set(TON, id).is_none(),
            )?;
            let mut new = row.clone();
            new.superseded_at_source_ms = None;
            delta.superseded_sets.push(SccpLcSupersessionV1 {
                set_id: head.latest_set_id,
                superseded_at_source_ms: at,
            });
            delta.new_sets.push(new);
            head.latest_set_id = id;
            head.latest_finalized = SccpLcPointV1 {
                source_height: id,
                block_hash: epoch.key_block_root_hash,
                source_time_ms: at,
            };
            head.last_progress_taira_ms = now;
        }
        require(!delta.new_sets.is_empty())?;
        delta.head = Some(head);
        self.0.apply(TON, &delta);
        audit.accepted_delta_batches += 1;
        self.compare(view, client)
    }
}

#[derive(norito::derive::JsonSerialize)]
struct Sample {
    set_id: u64,
    key_hex: String,
    row_sha256: String,
    frame_sha256: String,
    superseded_at_source_ms: Option<u64>,
}

impl Audit {
    pub(super) fn inspect(
        &mut self,
        header: &TonMcHeaderV1,
        bytes: &[u8],
        config: &[u8],
        epoch: &TonEpochV1,
    ) -> Check<()> {
        let details = crate::ton_native::disclosures::inspect(header, bytes, config).ok_or(())?;
        require(details.election[3] == epoch.stake_held_for)?;
        self.header_post_state_identity_checks += 1;
        self.config_29_openings += usize::from(details.config_29_opened);
        if !self.vertical_sequences.contains(&details.vertical) {
            self.vertical_sequences.push(details.vertical);
        }
        if !self.election_words.iter().any(|v| v == &details.election) {
            self.election_words.push(details.election.to_vec());
        }
        if !self.catchain_words.iter().any(|v| v == &details.catchain) {
            self.catchain_words.push(details.catchain.to_vec());
        }
        Ok(())
    }

    pub(super) fn bootstrap(
        &mut self,
        view: &View,
        init: &SccpInitializeLightClientActionV1,
        now: u64,
        id: u64,
        when: u64,
    ) -> Check<()> {
        let frame = PreparedLcFrameV1::bootstrap(
            &init.bootstrap.bytes,
            init.params.max_proof_bytes as usize,
            &budget(),
        )
        .map_err(|_| ())?;
        require(frame.work().native_headers == 2)?;
        stale(
            frame.verify_initialization(
                &GENESIS_PROFILES,
                view,
                TON,
                init.expected,
                &init.params,
                now,
            ),
            id,
            when,
        )?;
        stale(
            frame.verify_ton_bootstrap_through(&GENESIS_PROFILES, TON, now, now),
            id,
            when,
        )?;
        self.prepared_bootstrap_stale = true;
        Ok(())
    }

    pub(super) fn advance(
        &mut self,
        view: &View,
        input: &AdvanceSccpLightClientV1,
        now: u64,
        id: u64,
        when: u64,
    ) -> Check<()> {
        let max = view.client.ok_or(())?.params.max_advance_bytes as usize;
        let frame =
            PreparedLcFrameV1::advance(input.advance.as_bytes(), max, &budget()).map_err(|_| ())?;
        require(frame.work() == advance_work(TON, &input.advance).map_err(|_| ())?)?;
        stale(
            frame.verify_advance(&GENESIS_PROFILES, view, TON, now),
            id,
            when,
        )?;
        self.prepared_advance_frames_stale += 1;
        Ok(())
    }

    pub(super) fn inbound(
        &mut self,
        view: &View,
        claim: &SubmitSccpInboundMessageV1,
        now: u64,
        detached: &SccpVerifiedProofV1,
    ) -> Check<()> {
        let max = view.client.ok_or(())?.params.max_proof_bytes as usize;
        let frame =
            PreparedLcFrameV1::proof(claim.proof.as_bytes(), max, &budget()).map_err(|_| ())?;
        require(frame.work() == proof_work(TON, &claim.proof).map_err(|_| ())?)?;
        let result = frame
            .verify_proof(&GENESIS_PROFILES, view, TON, now)
            .map_err(|_| ())?;
        let SccpSourceProofV1::TonTestnet(p) = frame.get() else {
            return Err(());
        };
        let (signed_block, id, header) = match &p.masterchain {
            TonMasterchainAnchorV1::Signed(block) => (block, block.block_id, &block.header_proof),
            TonMasterchainAnchorV1::BackLink(link) => {
                self.inbound_uses_backlink = true;
                (&link.fresh, link.block_id, &link.header_proof)
            }
        };
        let (anchor, shard) =
            ton_open_masterchain_block(TON, id, header, Some(p.minter)).map_err(|_| ())?;
        let (source, _) = ton_open_masterchain_block(
            TON,
            signed_block.block_id,
            &signed_block.header_proof,
            None,
        )
        .map_err(|_| ())?;
        let epoch = view.epoch(source.prev_key_block_seqno)?;
        self.inbound_v1_signer_margin_ms = deadline(&epoch).checked_sub(now).ok_or(())?;
        self.inbound_masterchain_signatures = frame.work().ed25519_signature_checks;
        self.inbound_shard_blocks = p.shard_blocks.len();
        let event_block = p.shard_blocks.last().ok_or(())?.block_id;
        let locator = detached.event.locator();
        require(
            self.inbound_v1_signer_margin_ms > 0
                && self.inbound_masterchain_signatures > 0
                && shard == Some(p.shard_blocks.first().ok_or(())?.block_id)
                && result.finality.source_height == u64::from(id.seqno)
                && result.finality.block_hash == id.root_hash
                && result.finality.source_time_ms == u64::from(anchor.gen_utime) * 1000
                && result.event.into_detached() == detached.event
                && locator.source_height == u64::from(event_block.seqno)
                && locator.block_hash == event_block.root_hash
                && locator.index_in_block == u32::from(p.message_index)
                && detached.checkpoints.is_empty()
                && result.checkpoints.checkpoints().is_empty()
                && result.checkpoints.set_count() == 0
                && result.checkpoints.head().is_none()
                && result.checkpoints.superseded().is_empty(),
        )?;
        self.prepared_inbound_verified = true;
        Ok(())
    }

    // The native verifier already authenticated the complete transcript against
    // the shuffled masterchain list. Recount the weight from config 34 in
    // dictionary order. Config 28 changes order, never subset membership.
    pub(super) fn hop(
        &mut self,
        signer: &TonEpochV1,
        next: &TonEpochV1,
        block: &TonSignedBlockV1,
        header: &TonMcHeaderV1,
        now: u64,
        rejected: bool,
    ) -> Check<()> {
        let config = &signer.validators;
        let eligible = config
            .validators
            .get(..usize::from(config.main_validator_count))
            .ok_or(())?;
        let mut weights = BTreeMap::new();
        let mut total = 0_u128;
        for validator in eligible {
            let node = ton_validator_node_id_short_v1(&validator.public_key).ok_or(())?;
            require(weights.insert(node, validator.weight).is_none() && validator.weight > 0)?;
            total += u128::from(validator.weight);
        }
        let rows = match &block.signatures {
            TonBlockSignaturesV1::Ordinary(s) => {
                self.ordinary_blocks += 1;
                &s.signatures
            }
            TonBlockSignaturesV1::Simplex(s) => {
                self.simplex_blocks += 1;
                &s.signatures
            }
        };
        let mut weight = 0_u128;
        for row in rows {
            weight += u128::from(weights.remove(&row.node_id_short).ok_or(())?);
        }
        require(3 * weight > 2 * total && weight <= total && header.block_id == block.block_id)?;
        let share = u64::try_from(1_000_000 * weight / total).map_err(|_| ())?;
        self.minimum_signed_weight_ppm =
            Some(self.minimum_signed_weight_ppm.unwrap_or(share).min(share));
        if self.structured_controls.is_empty() {
            self.controls(signer, block, header)?;
        }
        if !rejected {
            require(lock(next) >= lock(signer))?;
            self.new_unlock_windows += usize::from(lock(next) > lock(signer));
            self.unchanged_unlock_windows += usize::from(lock(next) == lock(signer));
            self.headers_before_config_start += usize::from(header.gen_utime < config.valid_since);
            self.headers_at_or_after_config_end +=
                usize::from(header.gen_utime >= config.valid_until);
            self.latest_header_ms_past_config_end = self
                .latest_header_ms_past_config_end
                .max(u64::from(header.gen_utime.saturating_sub(config.valid_until)) * 1000);
            self.max_ms_from_signed_block_to_taira = self
                .max_ms_from_signed_block_to_taira
                .max(now.saturating_sub(u64::from(header.gen_utime) * 1000));
        }
        Ok(())
    }

    fn controls(
        &mut self,
        signer: &TonEpochV1,
        block: &TonSignedBlockV1,
        header: &TonMcHeaderV1,
    ) -> Check<()> {
        use TonNativeSourceError::{
            BrokenMasterchainLink, InvalidSignatures, InvalidValidatorSet, WrongNetwork,
        };
        let mut id = block.block_id;
        require(
            ton_open_masterchain_block(SccpNetworkV1::TonMainnet, id, &block.header_proof, None)
                == Err(WrongNetwork),
        )?;
        self.structured_controls.push("wrong_network".into());
        id.seqno ^= 1;
        require(
            ton_open_masterchain_block(TON, id, &block.header_proof, None)
                == Err(BrokenMasterchainLink),
        )?;
        self.structured_controls.push("wrong_sequence".into());
        let verify = |h: &TonMcHeaderV1, s: &TonBlockSignaturesV1| {
            ton_verify_masterchain_signatures_with(
                h,
                (&signer.validators).into(),
                s,
                &Memory::detached(),
            )
        };
        let mut wrong = *header;
        wrong.validator_list_hash_short ^= 1;
        require(verify(&wrong, &block.signatures) == Err(InvalidValidatorSet))?;
        self.structured_controls.push("wrong_subset".into());
        for name in [
            "wrong_catchain",
            "repeated_signature",
            "unordered_signatures",
            "no_quorum",
        ] {
            let mut sigs = block.signatures.clone();
            let (session, rows) = match &mut sigs {
                TonBlockSignaturesV1::Ordinary(s) => (&mut s.catchain_seqno, &mut s.signatures),
                TonBlockSignaturesV1::Simplex(s) => (&mut s.catchain_seqno, &mut s.signatures),
            };
            require(rows.len() >= 2)?;
            match name {
                "wrong_catchain" => *session ^= 1,
                "repeated_signature" => rows[1] = rows[0].clone(),
                "unordered_signatures" => rows.swap(0, 1),
                "no_quorum" => rows.truncate(1),
                _ => return Err(()),
            }
            require(verify(header, &sigs) == Err(InvalidSignatures))?;
            self.structured_controls.push(name.into());
        }
        for name in ["wrong_simplex_session", "wrong_slot", "wrong_candidate"] {
            let mut sigs = block.signatures.clone();
            let TonBlockSignaturesV1::Simplex(s) = &mut sigs else {
                return Err(());
            };
            let mut expected = InvalidSignatures;
            match name {
                "wrong_simplex_session" => s.session_id[0] ^= 1,
                "wrong_slot" => s.slot ^= 1,
                "wrong_candidate" => {
                    s.candidate_data.clear();
                    expected = TonNativeSourceError::InvalidSimplexTranscript;
                }
                _ => return Err(()),
            }
            require(verify(header, &sigs) == Err(expected))?;
            self.structured_controls.push(name.into());
        }
        Ok(())
    }

    pub(super) fn witness(&mut self, view: &View, wire: &[u8]) -> Check<()> {
        require(
            wire.len() == 16_372
                && digest(wire)
                    == "2c03a0aa0c457e30e3553ab89b3ed1c3136bc15a6623b3b8f505a30c5969ac18",
        )?;
        let proof: KeyedStateRowsV1 =
            norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
                .map_err(|_| ())?;
        require(
            norito::encode_canonical(&proof).map_err(|_| ())? == wire
                && proof.height == 22_416
                && hex::encode(proof.block_hash.as_ref()) == HEADER
                && hex::encode(proof.schema_hash) == SCHEMA
                && proof.rows.len() == 4,
        )?;
        let mut root = [0_u8; 32];
        hex::decode_to_slice(EXECUTED, &mut root).map_err(|_| ())?;
        let mut wrong = root;
        wrong[0] ^= 1;
        let mut wanted = BTreeMap::new();
        for id in [103_522_129_u64, 105_445_853, 105_454_866] {
            wanted.insert(
                ("world.sccp_light_client_sets", encode_adaptive(&(TON, id))),
                encode_adaptive(view.sets.get(&id).ok_or(())?),
            );
        }
        wanted.insert(
            ("world.sccp_light_clients", encode_adaptive(&TON)),
            encode_adaptive(&view.client.ok_or(())?),
        );
        for (row, ((table, key), expected)) in proof.rows.iter().zip(wanted) {
            require(
                row.position.table == table
                    && row.position.key == key
                    && row.value.as_deref() == Some(expected.as_slice()),
            )?;
            let verify = |root, bytes: &[u8]| {
                row.witness
                    .verify(&proof.schema_hash, root, &row.position, Some(bytes))
            };
            require(verify(&root, &expected) && !verify(&wrong, &expected))?;
            let mut altered = expected;
            *altered.last_mut().ok_or(())? ^= 1;
            require(!verify(&root, &altered))?;
            self.witnessed_rows += 1;
            self.witness_negative_checks += 2;
        }
        self.executed_root = Some(EXECUTED.to_owned());
        self.witness_sha256 = Some(digest(wire));
        require(self.witnessed_rows == 4)
    }

    pub(super) fn table(&mut self, view: &View) -> Check<()> {
        let client = view.client.ok_or(())?;
        self.client_key_hex = hex::encode(encode_adaptive(&TON));
        let mut hashes = Sha256::new();
        let mut values = Sha256::new();
        let mut entries = Sha256::new();
        for (&id, row) in &view.sets {
            require(
                id == row.set_id
                    && id == row.valid_from_source_height
                    && row.is_current() == (id == client.head.latest_set_id)
                    && !set_prune_due(row, &client.params, client.head.last_progress_taira_ms),
            )?;
            let bytes = encode_adaptive(row);
            let prepared =
                PreparedLcFrameV1::consensus_set(&row.set_bytes, row.set_bytes.len(), &budget())
                    .map_err(|_| ())?;
            require(prepared.get().to_frame().map_err(|_| ())? == row.set_bytes)?;
            self.prepared_set_frames += 1;
            let decoded: SccpLcConsensusSetV1 = decode_adaptive(&bytes).map_err(|_| ())?;
            require(decoded == *row)?;
            let hash = Sha256::digest(&bytes);
            hashes.update(hash);
            // SnapshotStorageEntry and SnapshotNoritoBlob in state/snapshot_storage.rs.
            // Lowercase hex avoids any ambiguity from JSON escaping.
            let key = format!(
                r#"{{"encoded_hex":"{}"}}"#,
                hex::encode(encode_adaptive(&(TON, id)))
            );
            let value = format!(r#"{{"encoded_hex":"{}"}}"#, hex::encode(&bytes));
            let entry = format!(r#"{{"key":{key},"value":{value}}}"#);
            values.update(Sha256::digest(value.as_bytes()));
            entries.update(Sha256::digest(entry.as_bytes()));
            self.superseded_rows += usize::from(!row.is_current());
            if matches!(id, 103_522_129 | 105_445_853) || id == client.head.latest_set_id {
                self.sample_rows.push(Sample {
                    set_id: id,
                    key_hex: hex::encode(encode_adaptive(&(TON, id))),
                    row_sha256: hex::encode(hash),
                    frame_sha256: digest(&row.set_bytes),
                    superseded_at_source_ms: row.superseded_at_source_ms,
                });
            }
        }
        self.set_inventory_sha256 = hex::encode(hashes.finalize());
        self.snapshot_value_inventory_sha256 = hex::encode(values.finalize());
        self.snapshot_entry_inventory_sha256 = hex::encode(entries.finalize());
        require(self.superseded_rows + 1 == view.sets.len())
    }
}
