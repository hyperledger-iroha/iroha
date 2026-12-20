//! Isolated historical measurements. V1 refusals remain refusals. The
//! independent native evidence checks never return an authorization.
use super::*;
use crate::v1::hashes;
use crate::{
    light_client::{
        SccpLcError, SccpLcSetDataV1, SccpLcStateView, SccpNormalizedEventV1, SccpSourceEmitterV1,
        apply_advance_with_profiles, initialize_light_client_with_profiles,
        profile::{
            COMPILED_CATALOG, GENESIS_PROFILES, MAX_SOURCE_FUTURE_MS, SccpLcProfileRefV1,
            TON_MAX_HOPS_PER_ADVANCE, TON_TESTNET,
        },
        state::SccpLcConsensusSetRefV1,
        ton::TonEpochV1,
        verify_proof_with_profiles, weak_subjectivity_deadline_ms_with_profiles,
    },
    native_memory::Memory,
    ton_native::{
        TonBlockSignaturesV1, TonMcHeaderV1, TonValidatorConfigV1, ton_open_masterchain_block,
        ton_open_state_config_with, ton_verify_masterchain_signatures_with,
    },
};
use iroha_data_model::sccp::light_client::{SccpLcCheckpointV1, SccpLcConsensusSetV1};
use std::collections::{BTreeMap, BTreeSet};
#[path = "audit.rs"]
mod audit;
#[path = "coverage.rs"]
mod coverage;

// Approved contiguous ends after H22412. Each entry binds the length, full
// stream digest and exact preceding client. Never take pins from stdin.
const APPROVED: &[(usize, &str, &str)] = &[
    (
        2_682_179,
        "2b4233c560403a6fba5e5c388837e1675c6ed0ff3a7d5e2855f528ed0920df26",
        "b63590f957f71491463cd2092d90036c6e2ce34bdb5bac3313eac044ba7f621d",
    ),
    (
        2_687_561,
        "ff9aa83b7d98b0f2befac9dc5140bca8d502b2e4b4f6d2f0e29bcd9c7cce177b",
        "429663af8500ba4ad1427e18ca126c3258b1addc42737941bcc7947f1a74e5df",
    ),
    (
        2_692_865,
        "4f0538343636d1ccb4d891590aa7723192a2463a836ff917b359503e69000e07",
        "7b193ae8cdeaffe5820dc9decd3772b4bf758771ab717c4d33394943902f68c3",
    ),
    (
        2_703_389,
        "7bd986e77fd1bd313ad2c626ca5b78a1d96d796cf9c21adb1f5cac7e99b611f2",
        "4afbad7ab8e5335049ed429fb573e28b37986d6bcdfe1e2a46ea4c7769406f74",
    ),
    (
        2_713_913,
        "9bbf4b4930a386f0182a29e184f8a30b863bb57608a20360958d004d0ae8f49e",
        "e30e3230c5e889d03e3ed306c8e20d9ded918e99dbff1bda6a06e3059a60fe4d",
    ),
];
const SAMPLE_SIZE: usize = APPROVED[3].0;
const FINAL_SIZE: usize = APPROVED[APPROVED.len() - 1].0;

fn approved_height(data: &[u8]) -> Check<u64> {
    let mut length = STREAM_SIZE;
    let mut through = 22_412;
    for &(size, hash, _) in APPROVED {
        if data.len() == length {
            break;
        }
        require(size > length && digest(data.get(..size).ok_or(())?) == hash)?;
        length = size;
        through += 1;
    }
    require(data.len() == length)?;
    Ok(through)
}

// Reconstructed historical inputs for per-instruction comparisons only.
// A V1 chain starting at the proposal cannot exist because its bootstrap
// was already stale. Keep the archived prior epochs to audit duplicates.

#[derive(Default)]
struct View {
    client: Option<SccpLightClientV1>,
    sets: BTreeMap<u64, SccpLcConsensusSetV1>,
}
impl SccpLcStateView for View {
    fn light_client(&self, network: SccpNetworkV1) -> Option<SccpLightClientV1> {
        self.client.filter(|_| network == TON)
    }
    fn consensus_set(
        &self,
        network: SccpNetworkV1,
        set_id: u64,
    ) -> Option<SccpLcConsensusSetRefV1<'_>> {
        if network != TON {
            return None;
        }
        self.sets.get(&set_id).map(Into::into)
    }
    fn checkpoint(&self, _: SccpNetworkV1, _: u64) -> Option<SccpLcCheckpointV1> {
        None
    }
}

impl View {
    fn record(&mut self, epoch: &TonEpochV1) -> Check<()> {
        let set_id = u64::from(epoch.key_block_seqno);
        let set_bytes = SccpLcSetDataV1::TonTestnet(epoch.clone())
            .to_frame()
            .map_err(|_| ())?;
        require(
            self.sets
                .insert(
                    set_id,
                    SccpLcConsensusSetV1 {
                        set_id,
                        valid_from_source_height: set_id,
                        superseded_at_source_ms: None,
                        set_bytes,
                    },
                )
                .is_none(),
        )
    }
    fn epoch(&self, id: u32) -> Check<TonEpochV1> {
        let record = self.sets.get(&u64::from(id)).ok_or(())?;
        let SccpLcSetDataV1::TonTestnet(value) =
            SccpLcSetDataV1::from_frame(&record.set_bytes).map_err(|_| ())?
        else {
            return Err(());
        };
        Ok(value)
    }
}

fn open(header: &TonMcHeaderV1, proof: &[u8]) -> Check<TonEpochV1> {
    require(header.key_block)?;
    let hash = header.new_state_hash.ok_or(())?;
    let opened =
        ton_open_state_config_with(TON, &hash, proof, &Memory::detached()).map_err(|_| ())?;
    let config = opened.validators.as_ref();
    // Properties of this fixed trace, not admissibility rules.
    require(
        config.valid_until.checked_sub(config.valid_since) == Some(3600)
            && opened.stake_held_for == 1800,
    )?;
    Ok(TonEpochV1 {
        key_block_seqno: header.block_id.seqno,
        key_block_root_hash: header.block_id.root_hash,
        validators: TonValidatorConfigV1 {
            valid_since: config.valid_since,
            valid_until: config.valid_until,
            main_validator_count: config.main_validator_count,
            shuffle_masterchain_validators: config.shuffle_masterchain_validators,
            validators: config.validators.to_vec(),
        },
        stake_held_for: opened.stake_held_for,
    })
}
fn lock(epoch: &TonEpochV1) -> u64 {
    (u64::from(epoch.validators.valid_until) + u64::from(epoch.stake_held_for)) * 1000
}
fn deadline(epoch: &TonEpochV1) -> u64 {
    lock(epoch).saturating_sub(TON_TESTNET.freshness_margin_ms)
}

// Signed key-block data and projected public client state, before any
// comparison with the API observations. No offset enters this verifier.
#[derive(norito::derive::JsonSerialize)]
struct TimingCut {
    height: u64,
    light_client: SccpLightClientV1,
    distinct_epochs: usize,
    latest_stake_unlock_ms: u64,
    latest_v1_deadline_ms: u64,
}

impl View {
    fn timing_cut(&self, height: u64) -> Check<TimingCut> {
        let light_client = self.client.ok_or(())?;
        let newest = self.epoch(u32::try_from(light_client.head.latest_set_id).map_err(|_| ())?)?;
        let latest_v1_deadline_ms =
            weak_subjectivity_deadline_ms_with_profiles(&GENESIS_PROFILES, self, TON)
                .map_err(|_| ())?;
        require(latest_v1_deadline_ms == deadline(&newest))?;
        Ok(TimingCut {
            height,
            light_client,
            distinct_epochs: self.sets.len(),
            latest_stake_unlock_ms: lock(&newest),
            latest_v1_deadline_ms,
        })
    }
}

#[derive(Default, norito::derive::JsonSerialize)]
struct Findings {
    audit: audit::Audit,
    coverage: Option<coverage::Coverage>,
    height: u64,
    computed_client_sha256: String,
    light_client: Option<SccpLightClientV1>,
    latest_stake_unlock_ms: u64,
    latest_v1_deadline_ms: u64,
    recorded_profile_hash: String,
    active_profiles_policy_hash: String,
    local_ton_mainnet_v1_hash: String,
    local_genesis_selection_hash: String,
    historical_genesis_selection_hash: String,
    compared_profiles: Vec<String>,
    differing_other_v1_profiles: Vec<usize>,
    local_catalog_matches_v2: bool,
    v1_bootstrap_stale_from_ms: u64,
    bootstrap_ms_after_lock: u64,
    v1_stale_advance_inputs: u32,
    accepted_advances: u32,
    rejected_stale_guard_duplicates: u32,
    accepted_hops: u32,
    rejected_repeated_hops: u32,
    accepted_hop_signatures: usize,
    repeated_hop_signatures: usize,
    accepted_hops_after_lock: u32,
    max_accepted_hop_ms_after_lock: u64,
    timing_cuts: Vec<TimingCut>,
    max_accepted_signer_lag_ms: u64,
    max_duplicate_signer_lag_ms: u64,
    max_new_epoch_lag_ms: u64,
    accepted_hops_stale_v1: u32,
    distinct_epochs: usize,
    inbound_verified: bool,
    negative_controls: u32,
}

fn signed(
    header: &TonMcHeaderV1,
    signer: &TonEpochV1,
    signatures: &TonBlockSignaturesV1,
) -> Check<()> {
    require(header.prev_key_block_seqno == signer.key_block_seqno)?;
    ton_verify_masterchain_signatures_with(
        header,
        (&signer.validators).into(),
        signatures,
        &Memory::detached(),
    )
    .map_err(|_| ())
}

fn controls(
    header: &TonMcHeaderV1,
    signer: &TonEpochV1,
    sig: &TonBlockSignaturesV1,
    config: &[u8],
) -> Check<()> {
    let mut altered = sig.clone();
    let rows = match &mut altered {
        TonBlockSignaturesV1::Ordinary(s) => &mut s.signatures,
        TonBlockSignaturesV1::Simplex(s) => &mut s.signatures,
    };
    *rows
        .first_mut()
        .ok_or(())?
        .signature
        .first_mut()
        .ok_or(())? ^= 1;
    require(signed(header, signer, &altered).is_err())?;
    let mut altered = *header;
    altered.block_id.root_hash[0] ^= 1;
    require(signed(&altered, signer, sig).is_err())?;
    let mut altered = *header;
    altered.new_state_hash.as_mut().ok_or(())?[0] ^= 1;
    require(open(&altered, config).is_err())
}

impl Findings {
    fn advance(
        &mut self,
        view: &mut View,
        now: u64,
        input: &AdvanceSccpLightClientV1,
        rejected: bool,
    ) -> Check<()> {
        let client = view.client.ok_or(())?;
        let SccpLcAdvanceV1::TonTestnet(update) =
            SccpLcAdvanceV1::from_frame(input.advance.as_bytes()).map_err(|_| ())?
        else {
            return Err(());
        };
        let count = update.hops.len();
        require(
            input.network == TON
                && count > 0
                && count <= TON_MAX_HOPS_PER_ADVANCE
                && count <= client.params.max_updates_per_advance as usize,
        )?;
        require(
            input
                .expected_state_hash
                .is_some_and(|guard| (guard != client.state_hash) == rejected),
        )?;
        // Invoke the native V1 check even where Core would stop at the
        // earlier guard check. No synthetic time and no alternative profile.
        let Err(SccpLcError::StaleSigningSet {
            set_id,
            stale_from_ms,
        }) = apply_advance_with_profiles(&GENESIS_PROFILES, view, TON, &input.advance, now)
        else {
            return Err(());
        };
        self.v1_stale_advance_inputs += 1;
        self.audit
            .advance(view, input, now, set_id, stale_from_ms)?;
        let mut signer = view.epoch(u32::try_from(set_id).map_err(|_| ())?)?;
        require(stale_from_ms == deadline(&signer) && now >= stale_from_ms)?;
        if rejected {
            require(set_id < client.head.latest_set_id)?;
            self.rejected_stale_guard_duplicates += 1;
        } else {
            require(
                set_id == client.head.latest_set_id
                    && signer.key_block_root_hash == client.head.latest_finalized.block_hash
                    && weak_subjectivity_deadline_ms_with_profiles(&GENESIS_PROFILES, view, TON)
                        == Ok(stale_from_ms),
            )?;
            self.accepted_advances += 1;
        }
        // Open and check each native transcript independently of the V1
        // failure. The result is evidence only and never a V1 advance delta.
        for hop in &update.hops {
            let (header, _) =
                ton_open_masterchain_block(TON, hop.block.block_id, &hop.block.header_proof, None)
                    .map_err(|_| ())?;
            let time = u64::from(header.gen_utime) * 1000;
            require(
                time <= TON_TESTNET.supported_until_ms
                    && time <= now.saturating_add(MAX_SOURCE_FUTURE_MS)
                    && header.block_id.seqno > signer.key_block_seqno,
            )?;
            signed(&header, &signer, &hop.block.signatures)?;
            let next = open(&header, &hop.config_proof)?;
            self.audit
                .inspect(&header, &hop.block.header_proof, &hop.config_proof, &next)?;
            self.audit
                .hop(&signer, &next, &hop.block, &header, now, rejected)?;
            if self.accepted_hops == 0 {
                controls(&header, &signer, &hop.block.signatures, &hop.config_proof)?;
                self.negative_controls += 3;
            }
            let count = match &hop.block.signatures {
                TonBlockSignaturesV1::Ordinary(s) => s.signatures.len(),
                TonBlockSignaturesV1::Simplex(s) => s.signatures.len(),
            };
            if rejected {
                require(view.epoch(next.key_block_seqno)? == next)?;
                self.rejected_repeated_hops += 1;
                self.repeated_hop_signatures += count;
                self.max_duplicate_signer_lag_ms = self
                    .max_duplicate_signer_lag_ms
                    .max(now.saturating_sub(deadline(&signer)));
            } else {
                self.accepted_hops += 1;
                self.accepted_hop_signatures += count;
                self.accepted_hops_stale_v1 += u32::from(now >= deadline(&signer));
                self.max_accepted_signer_lag_ms = self
                    .max_accepted_signer_lag_ms
                    .max(now.saturating_sub(deadline(&signer)));
                self.max_new_epoch_lag_ms = self
                    .max_new_epoch_lag_ms
                    .max(now.saturating_sub(deadline(&next)));
                self.accepted_hops_after_lock += u32::from(now > lock(&signer));
                self.max_accepted_hop_ms_after_lock = self
                    .max_accepted_hop_ms_after_lock
                    .max(now.saturating_sub(lock(&signer)));
                let prior = view
                    .sets
                    .get_mut(&u64::from(signer.key_block_seqno))
                    .ok_or(())?;
                require(prior.superseded_at_source_ms.replace(time).is_none())?;
                view.record(&next)?;
            }
            signer = next;
        }
        Ok(())
    }

    fn inbound(
        &mut self,
        view: &View,
        now: u64,
        wire: &[u8],
        network_id: &[u8; 32],
        minter: [u8; 32],
    ) -> Check<()> {
        let claim: SubmitSccpInboundMessageV1 = decode_adaptive(wire).map_err(|_| ())?;
        let result = verify_proof_with_profiles(&GENESIS_PROFILES, view, TON, &claim.proof, now)
            .map_err(|_| ())?;
        self.audit.inbound(view, &claim, now, &result)?;
        let SccpNormalizedEventV1::TransferToTaira {
            emitter,
            message_id,
            sender,
            nonce,
            payload_hash,
            ..
        } = result.event
        else {
            return Err(());
        };
        let transfer = SccpTransferPayloadRefV1::decode(&claim.payload).map_err(|_| ())?;
        let lane = transfer.lane_bytes(network_id).map_err(|_| ())?;
        require(
            !self.inbound_verified
                && emitter == SccpSourceEmitterV1::Ton(minter)
                && sender.codec == transfer.sender.codec
                && sender.bytes == transfer.sender.bytes
                && nonce == transfer.nonce
                && payload_hash == hashes::payload_hash(&claim.payload)
                && message_id == hashes::message_id(&lane, &payload_hash),
        )?;
        self.inbound_verified = true;
        let mut changed = SccpSourceProofV1::from_frame(claim.proof.as_bytes()).map_err(|_| ())?;
        let SccpSourceProofV1::TonTestnet(proof) = &mut changed else {
            return Err(());
        };
        *proof.transaction.first_mut().ok_or(())? ^= 1;
        let changed = changed.to_bytes().map_err(|_| ())?;
        require(verify_proof_with_profiles(&GENESIS_PROFILES, view, TON, &changed, now).is_err())?;
        self.negative_controls += 1;
        Ok(())
    }
}

// Reproduce the two historical commitments in the retained test at
// 4ee11f896dc90c7e275dd561dec64fb45f58f861, profile.rs:1094–1114.
// Only the original fixed TON mainnet identity omits its network prefix.
fn historical_ton_mainnet_v1() -> [u8; 32] {
    let mut bytes = b"SCCP/LC/PROFILE/TON/V1".to_vec();
    for value in [3_600_000_u64, 1_814_313_600_000, 16, 32, 60_000] {
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    hashes::keccak256(&[&bytes])
}

fn study(mut data: &[u8], witness: Option<&[u8]>, partial: bool) -> Check<Findings> {
    let through = approved_height(data)?;
    // Runs the earlier structural, nonce, liability and H22411 checks verbatim.
    let retained = replay(data.get(..STREAM_SIZE).ok_or(())?)?;
    require(
        digest(&encode_adaptive(&retained.client))
            == "b63590f957f71491463cd2092d90036c6e2ce34bdb5bac3313eac044ba7f621d",
    )?;
    let registration = proposal(
        REGISTER,
        "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96",
    )?;
    let [
        SccpGovernanceActionV1::ActivateLightClientProfile(v1),
        SccpGovernanceActionV1::ActivateLightClientProfile(v2),
        _,
    ] = registration.actions.as_slice()
    else {
        return Err(());
    };
    require(
        v1.network == TON
            && v1.version == 1
            && v1.profile_hash == TON_TESTNET.profile_hash()
            && v2.network == TON
            && v2.version == 2,
    )?;
    // Recompute only the active selection commitment from the original action.
    // The selection is never passed to any verifier or installed as policy.
    let recorded = SccpLcProfileRefV1 {
        version: v2.version,
        profile_hash: v2.profile_hash,
    };
    let mut selected = COMPILED_CATALOG.genesis().with(TON, recorded);
    // Public non-TON-testnet profile rows from capabilities.json at H22413.
    // Compare all rows against the separate API reply before reporting a match.
    let mut compared_profiles = Vec::new();
    let mut differing_other_v1_profiles = Vec::new();
    // TonTestnet was absent from the original three-profile genesis.
    let mut historical = b"SCCP/LC/ACTIVE_PROFILES/V1".to_vec();
    for (index, (network, hash)) in [
        (
            SccpNetworkV1::EthereumMainnet,
            "e7e04ec65e85124855e0c750a63de37a4485becc8ec698835f589e6e618b431c",
        ),
        (
            SccpNetworkV1::BscMainnet,
            "195489d8f3c2952084674e3a8655b9f5edb6f6629cece8dc04af94a0917aee96",
        ),
        (
            SccpNetworkV1::TonMainnet,
            "382b26fc664b201b57fd26e22ae126e24c661fe8119ba9599cb5a7657c1274ca",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut profile_hash = [0; 32];
        hex::decode_to_slice(hash, &mut profile_hash).map_err(|_| ())?;
        let row = SccpLcProfileRefV1 {
            version: 1,
            profile_hash,
        };
        if network == SccpNetworkV1::TonMainnet {
            require(profile_hash == historical_ton_mainnet_v1())?;
        }
        historical.extend_from_slice(&row.version.to_be_bytes());
        historical.extend_from_slice(&row.profile_hash);
        if selected.get(network) != Some(row) {
            differing_other_v1_profiles.push(index);
        }
        selected = selected.with(network, row);
        compared_profiles.push(hash.to_owned());
    }
    let historical_genesis_selection_hash = hex::encode(hashes::keccak256(&[&historical]));
    require(
        historical_genesis_selection_hash
            == "89c965379c9d2e94b0d60310d1eafd1a982b0c5d2974d8664f88783d52426115",
    )?;
    compared_profiles.push(hex::encode(recorded.profile_hash));
    let proposal = proposal(
        INITIALIZE,
        "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be",
    )?;
    let [SccpGovernanceActionV1::InitializeLightClient(init), _] = proposal.actions.as_slice()
    else {
        return Err(());
    };
    let mut view = View::default();
    let mut projected = Replay::initialize()?;
    let now = projected.client.head.last_progress_taira_ms;
    let Err(SccpLcError::StaleSigningSet {
        set_id,
        stale_from_ms,
    }) = initialize_light_client_with_profiles(
        &GENESIS_PROFILES,
        &view,
        TON,
        init.expected,
        &init.params,
        &init.bootstrap,
        now,
    )
    else {
        return Err(());
    };
    let SccpLcBootstrapDataV1::TonTestnet(source) =
        SccpLcBootstrapDataV1::from_frame(&init.bootstrap.bytes).map_err(|_| ())?
    else {
        return Err(());
    };
    let (header, _) = ton_open_masterchain_block(TON, source.block_id, &source.header_proof, None)
        .map_err(|_| ())?;
    let epoch = open(&header, &source.config_proof)?;
    require(
        set_id == projected.client.head.latest_set_id
            && stale_from_ms == deadline(&epoch)
            && now > lock(&epoch),
    )?;
    let mut report = Findings {
        recorded_profile_hash: hex::encode(v2.profile_hash),
        active_profiles_policy_hash: hex::encode(selected.policy_hash()),
        local_ton_mainnet_v1_hash: hex::encode(GENESIS_PROFILES.ton.profile_hash()),
        local_genesis_selection_hash: hex::encode(COMPILED_CATALOG.genesis().policy_hash()),
        historical_genesis_selection_hash,
        compared_profiles,
        differing_other_v1_profiles,
        local_catalog_matches_v2: COMPILED_CATALOG.check(TON, recorded).is_ok(),
        v1_bootstrap_stale_from_ms: stale_from_ms,
        bootstrap_ms_after_lock: now - lock(&epoch),
        max_new_epoch_lag_ms: now - stale_from_ms,
        ..Findings::default()
    };
    report
        .audit
        .bootstrap(&view, init, now, set_id, stale_from_ms)?;
    report
        .audit
        .inspect(&header, &source.header_proof, &source.config_proof, &epoch)?;
    view.record(&epoch)?;
    let mut storage = audit::Storage::install(&view, projected.client)?;
    let mut predecessor = None;
    let mut seen = BTreeSet::new();
    while !data.is_empty() {
        let Record {
            height,
            now,
            kind,
            rejected,
            wire,
        } = record(&mut data)?;
        view.client = Some(projected.client);
        if height == 22_417 {
            predecessor = Some(view.sets.clone());
        }
        if height > 22_412 {
            require(height == report.height + 1 && kind == 0 && !rejected)?;
            let i = usize::try_from(height - 22_413).map_err(|_| ())?;
            require(digest(&encode_adaptive(&projected.client)) == APPROVED.get(i).ok_or(())?.2)?;
        }
        match kind {
            0 => {
                require(if rejected {
                    seen.contains(wire)
                } else {
                    seen.insert(wire)
                })?;
                let input: AdvanceSccpLightClientV1 = decode_adaptive(wire).map_err(|_| ())?;
                report.advance(&mut view, now, &input, rejected)?;
                projected.advance(wire, now, rejected)?;
                storage.apply(&mut report.audit, &view, &projected.client, now, rejected)?;
                require(
                    view.sets
                        .last_key_value()
                        .is_some_and(|(&id, _)| id == projected.client.head.latest_set_id),
                )?;
            }
            1 => projected.outbound(wire)?,
            2 => {
                report.inbound(
                    &view,
                    now,
                    wire,
                    proposal.network_id.as_bytes(),
                    projected.minter,
                )?;
                projected.receive(wire)?;
            }
            _ => return Err(()),
        }
        if height > 22_412 {
            view.client = Some(projected.client);
            report.timing_cuts.push(view.timing_cut(height)?);
        }
        report.height = height;
    }
    report.distinct_epochs = view.sets.len();
    report.computed_client_sha256 = digest(&encode_adaptive(&projected.client));
    report.light_client = Some(projected.client);
    view.client = report.light_client;
    report.audit.table(&view)?;
    if let Some(before) = predecessor {
        report.coverage = Some(coverage::project(&before, &view)?);
    }
    if let Some(wire) = witness {
        match through {
            22_416 => report.audit.witness(&view, wire)?,
            22_417 => report
                .coverage
                .as_mut()
                .ok_or(())?
                .verify(&view, wire, partial)?,
            _ => return Err(()),
        }
    }
    let last = view.timing_cut(through)?;
    report.latest_stake_unlock_ms = last.latest_stake_unlock_ms;
    report.latest_v1_deadline_ms = last.latest_v1_deadline_ms;
    require(
        report.height == through
            && report.inbound_verified
            && report.negative_controls == 4
            && projected.liability == 0
            && projected.nonce == 1
            && projected.inbound == 1
            && projected.advances == report.accepted_advances
            && projected.hops == report.accepted_hops
            && projected.rejected == report.rejected_stale_guard_duplicates,
    )?;
    Ok(report)
}

pub(crate) fn main() {
    let mut data = Vec::new();
    let mut args = std::env::args_os().skip(1);
    let (split, limit, partial) = match args.next() {
        None => (0, FINAL_SIZE, false),
        Some(v) if v == "--witness" => (SAMPLE_SIZE, SAMPLE_SIZE + 262_144, false),
        Some(v) if v == "--coverage" => (FINAL_SIZE, FINAL_SIZE + coverage::MAX_BYTES, false),
        Some(v) if v == "--subset" => (FINAL_SIZE, FINAL_SIZE + coverage::MAX_BYTES, true),
        _ => std::process::exit(1),
    };
    if io::stdin()
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .is_ok()
        && data.len() <= limit
        && args.next().is_none()
        && data.len() > split
        && let Ok(result) = if split != 0 {
            study(&data[..split], Some(&data[split..]), partial)
        } else {
            study(&data, None, false)
        }
        && let Ok(text) = norito::json::to_json(&result)
    {
        println!("{text}");
        return;
    }
    eprintln!("TON evidence mismatch");
    std::process::exit(1)
}
