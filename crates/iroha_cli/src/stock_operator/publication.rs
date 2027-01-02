//! Readers rebuild trust from genesis on every cold start. The mirror contains only
//! public, authenticated frames. It can never establish a starting checkpoint.
use super::*;

const LOCK: &str = "stock-publisher.lock";
const RECEIPT_LOCK: &str = "stock-receipt.lock";
const RESPONSE_LIMIT: usize = StockWitnessCollectorV1::MAX_RESPONSE_BYTES;

mod stream;
pub(super) use stream::Stream;

struct Mirror {
    dir: PrivateDirectory,
    lock: std::fs::File,
}

impl Mirror {
    fn open(root: &Path, network: NetworkId) -> Result<Self> {
        let parent = OwnerDirectory::open(root)?;
        let name = hex::encode(network.as_bytes());
        let dir = match parent.open_private_child_optional(&name)? {
            Some(dir) => dir,
            None => parent.create_private_child(&name)?,
        };
        let lock = dir.open_ownership_lock(LOCK)?;
        lock.try_lock().map_err(std::io::Error::from)?;
        dir.require_same_lock(LOCK, &lock)?;
        Ok(Self { dir, lock })
    }

    fn put(&self, name: &str, height: u64, frame: &[u8], current: bool) -> Result<()> {
        self.dir.require_same_lock(LOCK, &self.lock)?;
        let bytes = framed(height, frame)?;
        if current && let Some(previous) = self.dir.read_optional(name, FRAME_LIMIT + 8)? {
            let (prior, _) = split(&previous)?;
            // Late receipt backfill must never replace a newer live observation.
            if prior > height {
                return Ok(());
            }
            if prior < height {
                self.dir.write_atomic(name, &bytes, PublishMode::Replace)?;
                return Ok(());
            }
        }
        immutable(&self.dir, name, &bytes)
    }

    // Honest replicas may have collected different valid quorums. Never
    // replace a published page. If its bytes differ, independently authenticate
    // the retained step from the same parent and compare the full PQ lineage.
    // Before Taira's cut there is no PQ digest. Compare the actual native
    // commitments instead and require identical bytes for the genesis result.
    fn history_page(
        &self,
        mut parent: SumeragiPqVerifierV1,
        verified: &SumeragiPqVerifierV1,
        expected: Option<&VerifiedSumeragiBlock>,
        frame: &[u8],
    ) -> Result<()> {
        let height = verified
            .authenticated_height()
            .ok_or_else(|| eyre!("missing verified height"))?;
        let name = format!("history-{height}.stock");
        self.dir.require_same_lock(LOCK, &self.lock)?;
        let Some(prior) = self.dir.read_optional(&name, FRAME_LIMIT + 8)? else {
            return self.put(&name, height, frame, false);
        };
        let (stored, bytes) = split(&prior)?;
        ensure!(stored == height, "incorrect retained history height");
        if bytes == frame {
            return Ok(());
        }
        let page: StockHistoryPageV1 = decode(bytes)?;
        match (page.genesis, page.successors.as_slice(), expected) {
            (Some(proof), [], None) if height == 1 && verified.tip_digest().is_some() => {
                parent.verify_genesis(&proof)?;
            }
            (None, [step], None) if parent.uses_taira_archive(height) => {
                ensure!(
                    step.next_keys.is_none() && step.votes.is_empty() && step.beacon.is_none(),
                    "unexpected archived execution votes or beacon evidence"
                );
                parent.verify_taira_archive_step(&step.proof)?;
                ensure!(
                    parent.taira_archive_decision().is_some()
                        && parent.taira_archive_decision() == verified.taira_archive_decision(),
                    "conflicting archived Stock decision at {height}"
                );
            }
            (None, [step], Some(expected)) if height > 1 => {
                let retained = parent.verify_with_beacon(
                    &step.proof,
                    step.next_keys.as_deref(),
                    &step.votes,
                    step.beacon.as_deref(),
                )?;
                ensure!(
                    retained.core_hash() == expected.core_hash()
                        && retained.result() == expected.result(),
                    "conflicting native Stock history at {height}"
                );
            }
            _ => return Err(eyre!("invalid retained Stock history page at {height}")),
        }
        ensure!(
            parent.authenticated_height() == Some(height)
                && parent.tip_digest() == verified.tip_digest(),
            "conflicting authenticated Stock lineage at {height}"
        );
        Ok(())
    }
}

fn framed(height: u64, frame: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        (1..=FRAME_LIMIT).contains(&frame.len()),
        "invalid mirror frame size"
    );
    let mut bytes = Vec::with_capacity(frame.len() + 8);
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(frame);
    Ok(bytes)
}

fn retained(dir: &PrivateDirectory, name: &str, height: u64) -> Result<Vec<u8>> {
    let bytes = dir.read(name, FRAME_LIMIT + 8)?;
    let (observed, frame) = split(&bytes)?;
    ensure!(observed == height, "misdirected mirror frame");
    Ok(frame.to_vec())
}

fn split(bytes: &[u8]) -> Result<(u64, &[u8])> {
    ensure!(bytes.len() > 8, "truncated Stock frame");
    Ok((u64::from_be_bytes(bytes[..8].try_into()?), &bytes[8..]))
}

struct Tip {
    trust: StockTrustV1,
    verifier: SumeragiPqVerifierV1,
    block: VerifiedSumeragiBlock,
    proof: SumeragiFinalityProof,
}

// The independently pinned policy chooses the only permitted file format at
// each height. A missing execution quorum never falls back to a native proof.
fn read_step(archive: &Path, height: u64, activation: Option<u64>) -> Result<StockSuccessorV1> {
    if activation.is_some_and(|cut| height <= cut) {
        return Ok(StockSuccessorV1 {
            proof: PqArchivedDecisionV1::read_taira_native(archive, height)?,
            next_keys: None,
            votes: Vec::new(),
            beacon: None,
        });
    }
    let decision = PqArchivedDecisionV1::read(archive, height)?;
    Ok(StockSuccessorV1 {
        proof: decision.proof,
        next_keys: decision.next_keys,
        votes: decision.votes,
        beacon: decision.beacon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;

    #[test]
    fn native_archive_is_only_read_through_the_explicit_taira_cut() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let archive = OwnerDirectory::open(tmp.path())?.create_private_child("archive")?;
        let mut fixture = NativeFinalityFixture::start("stock-native-archive");
        for height in 2..=3 {
            let block = fixture.block_with_submitted_work(fixture.next_header());
            let proof = fixture.certify(block);
            immutable(
                &archive,
                &format!("native-{height:020}.norito"),
                &norito::encode_canonical(&proof)?,
            )?;
        }
        let native = read_step(archive.path(), 2, Some(2))?;
        assert_eq!(native.proof.height(), 2);
        assert!(native.votes.is_empty() && native.next_keys.is_none() && native.beacon.is_none());
        assert!(read_step(archive.path(), 2, None).is_err());
        assert!(read_step(archive.path(), 3, Some(2)).is_err());
        Ok(())
    }
}

fn replay(
    source: &Prefix,
    policy: &StockDeploymentPolicyV1,
    local: Option<u8>,
    mirror: Option<&Mirror>,
    prior: Option<Tip>,
) -> Result<Tip> {
    replay_until(
        &source.export,
        source.decision_export.as_deref(),
        source.height,
        policy,
        local,
        mirror,
        prior,
    )
}

/// Validate a later PQ witness interval before commissioning. The candidate
/// deployment is still in memory, with no installed policy or public mirror.
/// A full replay binds each roster and sideframe to its original decision.
pub(super) fn require_handoff(export: &Path, policy: &StockDeploymentPolicyV1) -> Result<()> {
    use iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1;
    let height = policy
        .first
        .checked_sub(1)
        .ok_or_else(|| eyre!("missing Stock predecessor"))?;
    let tip = replay_until(export, None, height, policy, None, None, None)?;
    let boundary = tip
        .block
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("Stock interval must start immediately after a boundary"))?;
    // check_verified_step above has already matched the elected roster to
    // the supplied witnesses because the successor falls in the interval.
    ensure!(
        matches!(policy, StockDeploymentPolicyV1::Strict(_))
            && boundary.next.authorization.beacon == BeaconEpochBindingV1::PqV1
            && boundary.next.authorization.first_height == policy.first,
        "missing signed PQ handoff at the Stock interval"
    );
    Ok(())
}

fn replay_until(
    export: &Path,
    decision_export: Option<&Path>,
    through: u64,
    policy: &StockDeploymentPolicyV1,
    local: Option<u8>,
    mirror: Option<&Mirror>,
    prior: Option<Tip>,
) -> Result<Tip> {
    ensure!(
        (2..=policy.last).contains(&through),
        "height outside Stock history"
    );
    let activation = policy.activation_height();
    ensure!(
        activation.is_none_or(|h| through >= h),
        "Stock publication requires the pinned Taira activation proof"
    );
    ensure!(
        local.is_none() || (policy.first..=policy.last).contains(&through),
        "witness height outside Stock interval"
    );
    let export = OwnerDirectory::open(export)?;
    let local_archive = export.open_child("archive")?;
    // A public replica supplies availability only. It may have collected
    // another valid quorum and can never stand in for this validator's vote.
    let shared_archive = decision_export
        .map(|dir| OwnerDirectory::open(dir)?.open_child("archive"))
        .transpose()?;
    let decisions = shared_archive.as_ref().unwrap_or(&local_archive);
    // Height one alone is not quorum-bound. Defer publication until
    // the first successor has authenticated that exact execution.
    let mut pending_genesis = None;
    let (trust, mut verifier) = if let Some(retained) = prior {
        (retained.trust, retained.verifier)
    } else {
        // Imported policies must pass exactly the same profile checks as
        // newly commissioned policies, before publishing any history pages.
        let (trust, mut verifier) = policy.checked_parts()?;
        let proof: SumeragiFinalityProof = decode(&export.read_regular(
            "genesis-proof.norito",
            PqArchivedDecisionV1::MAX_NATIVE_BYTES,
        )?)?;
        let parent = mirror.map(|_| verifier.clone());
        verifier.verify_genesis(&proof)?;
        if let Some(parent) = parent {
            let page = StockHistoryPageV1 {
                genesis: Some(proof),
                successors: vec![],
            }
            .encode_frame()?;
            pending_genesis = Some((parent, page));
        }
        (trust, verifier)
    };
    let previous = verifier
        .authenticated_height()
        .ok_or_else(|| eyre!("missing Stock genesis"))?;
    ensure!(through > previous, "cannot rewind a live Stock publisher");
    for height in previous + 1..=through {
        // Migration-era native proofs, if any, stay with the local genesis.
        // Never switch sources because a decision is missing or invalid.
        let archive = if activation.is_some_and(|cut| height <= cut) {
            &local_archive
        } else {
            decisions
        };
        archive.revalidate()?;
        let decision = read_step(archive.path(), height, activation)
            .wrap_err_with(|| format!("unavailable decision at {height}"))?;
        archive.revalidate()?;
        if let Some(slot) = local.filter(|_| height == through)
            && !decision.votes.iter().any(|(index, _)| *index == slot)
        {
            // A valid quorum may omit this validator. Require its own execution
            // vote separately in that case, over precisely the same challenge.
            let frame = local_archive
                .read_regular(
                    format!("vote-{height:020}.norito"),
                    PqVoteCollectorV1::MAX_FRAME_BYTES,
                )
                .wrap_err_with(|| format!("unavailable local execution vote at {height}"))?;
            let mut collector = PqVoteCollectorV1::new_with_beacon(
                &mut verifier,
                &decision.proof,
                decision.next_keys.as_deref(),
                decision.beacon.as_deref(),
            )?;
            collector.accept(&frame)?;
            ensure!(
                collector.has_verified_slot(slot),
                "missing local execution vote"
            );
        }
        let publication = mirror.map(|mirror| (mirror, verifier.clone()));
        let block = if verifier.uses_taira_archive(height) {
            ensure!(
                decision.next_keys.is_none()
                    && decision.votes.is_empty()
                    && decision.beacon.is_none(),
                "unexpected archived execution votes or beacon evidence at {height}"
            );
            verifier
                .verify_taira_archive_step(&decision.proof)
                .wrap_err_with(|| format!("unauthenticated Taira history at {height}"))?;
            None
        } else {
            let block = verifier
                .verify_with_beacon(
                    &decision.proof,
                    decision.next_keys.as_deref(),
                    &decision.votes,
                    decision.beacon.as_deref(),
                )
                .wrap_err_with(|| format!("unauthenticated execution at {height}"))?;
            // Check the authenticated handoff and every subsequent role assignment
            // using the same pins and height rules as wallet history verification.
            trust.check_verified_step(&verifier, &block, decision.next_keys.as_deref())?;
            if activation.and_then(|cut| cut.checked_add(1)) == Some(height) {
                // The configured race interval can start later. Its first assigned
                // execution and voting keys must still own the first upgraded block.
                verifier.require_taira_mldsa_execution()?;
                ensure!(
                    verifier.keys() == policy.initial_keys.as_slice()
                        && block
                            .commitment()
                            .schedule
                            .current
                            .committee
                            .iter()
                            .map(|seat| seat.validator.public_key())
                            .eq(policy.witnesses.iter().map(|(native, _)| native)),
                    "unrecognized Taira activation roster"
                );
            }
            Some(block)
        };
        if let Some((mirror, parent)) = publication {
            if let Some((initial, page)) = pending_genesis.take() {
                mirror.history_page(initial, &parent, None, &page)?;
            }
            let page = StockHistoryPageV1 {
                genesis: None,
                successors: vec![StockSuccessorV1 {
                    proof: decision.proof.clone(),
                    next_keys: decision.next_keys,
                    votes: decision.votes,
                    beacon: decision.beacon,
                }],
            }
            .encode_frame()?;
            mirror.history_page(parent, &verifier, block.as_ref(), &page)?;
        }
        if height == through {
            return Ok(Tip {
                trust,
                verifier,
                block: block.ok_or_else(|| eyre!("missing current Stock proof"))?,
                proof: decision.proof,
            });
        }
    }
    Err(eyre!("empty Stock history"))
}

pub(super) fn history(source: &Prefix, root: &Path) -> Result<()> {
    let policy = commissioning::policy(&source.policy)?;
    let mirror = Mirror::open(root, policy.network)?;
    replay(source, &policy, None, Some(&mirror), None)?;
    Ok(())
}

fn selection(
    read: &Read,
    block: &VerifiedSumeragiBlock,
    schema: StockStatePolicyV1,
) -> Result<(ReplayGameSessionV1, StockMembershipV1)> {
    let height = block.height();
    let hash = block.header().hash();
    let session = hex::encode(read.session.as_ref());
    let path = read.row.clone().unwrap_or_else(|| {
        read.source.export.join("sessions").join(format!(
            "session-{session}-{height:020}-{}.norito",
            hex::encode(hash.as_ref())
        ))
    });
    let bytes = iroha_fs::read_regular(path, MAX_STATE_ROWS_FRAME_BYTES_V1)?;
    let mut rows: KeyedStateRowsV1 = decode(&bytes)?;
    ensure!(
        rows.height == height
            && rows.block_hash == hash
            && rows.rows.len() == 1
            && matches!(schema,StockStatePolicyV1::Keyed(digest) if rows.schema_hash==digest),
        "expected one scoped row at the selected keyed execution"
    );
    let row = rows.rows.remove(0);
    ensure!(
        row.position.table == "world.replay_game_sessions"
            && row.position.key == read.session.encode(),
        "wrong session selector"
    );
    let value = row
        .value
        .ok_or_else(|| eyre!("missing session at this execution"))?;
    ensure!(
        (1..=4 * 1024 * 1024).contains(&value.len()),
        "invalid Stock session size"
    );
    ensure!(
        row.witness.verify(
            &rows.schema_hash,
            block.execution().world_state_root.as_ref(),
            &row.position,
            Some(&value)
        ),
        "unauthenticated Stock row"
    );
    let record = norito::core::with_decode_limits_scope(
        norito::canonical_decode_limits(value.len()),
        || ReplayGameSessionV1::decode_all(&mut value.as_slice()),
    )?;
    ensure!(record.encode() == value, "noncanonical Stock session");
    ensure!(
        matches!(
            record.manifest.access,
            iroha_data_model::game::GameAccessV1::Public
        ),
        "only public Stock sessions can be published"
    );
    Ok((record, StockMembershipV1::Keyed(row.witness)))
}

fn response_name(read: &Read) -> String {
    format!(
        "witness-{}-{:020}.norito",
        hex::encode(read.session.as_ref()),
        read.source.height
    )
}

fn signer(policy: &StockDeploymentPolicyV1, home: &Path) -> Result<(u8, commissioning::Custody)> {
    let custody = commissioning::open(home)?;
    ensure!(custody.network == policy.network, "wrong witness network");
    let slot = u8::try_from(
        policy
            .witnesses
            .iter()
            .position(|(validator, witness)| {
                validator == &custody.validator && witness == custody.key.public_key()
            })
            .ok_or_else(|| eyre!("wrong witness assignment"))?,
    )?;
    Ok((slot, custody))
}

pub(super) fn witness(read: &Read, home: &Path) -> Result<()> {
    let policy = commissioning::policy(&read.source.policy)?;
    let (slot, custody) = signer(&policy, home)?;
    let tip = replay(&read.source, &policy, Some(slot), None, None)?;
    attest(read, &policy, &tip, slot, &custody)
}

fn attest(
    read: &Read,
    policy: &StockDeploymentPolicyV1,
    tip: &Tip,
    slot: u8,
    custody: &commissioning::Custody,
) -> Result<()> {
    let (session, row) = selection(read, &tip.block, policy.schema)?;
    let pending = tip
        .trust
        .prepare(&tip.verifier, &tip.proof, &row, read.session, &session)?;
    // ML-DSA signatures can differ on a retry. Persist the original, bound
    // to this exact message and slot, before exposing any public bytes.
    let name = response_name(read);
    let message = *pending.witness_message();
    let frame = if let Some(record) = custody
        .records
        .read_optional(&name, RESPONSE_LIMIT + 1024)?
    {
        let (assigned, digest, response): (u8, [u8; 48], Vec<u8>) = decode(&record)?;
        ensure!(
            assigned == slot && digest == message,
            "conflicting Stock attestation"
        );
        pending.collect_witnesses().accept(&response)?;
        response
    } else {
        ensure!(
            custody
                .output
                .read_optional(&name, RESPONSE_LIMIT)?
                .is_none(),
            "missing original Stock attestation"
        );
        let frame = pending.publish_witness(slot, &custody.key)?;
        let record = norito::encode_canonical(&(slot, message, frame.clone()))?;
        custody
            .records
            .write_atomic(&name, &record, PublishMode::CreateNew)?;
        frame
    };
    immutable(&custody.output, &name, &frame)
}

pub(super) fn publish(read: &Read, responses: &[PathBuf], root: &Path) -> Result<()> {
    ensure!(
        (1..=31).contains(&responses.len()),
        "invalid witness directory count"
    );
    let policy = commissioning::policy(&read.source.policy)?;
    let mirror = Mirror::open(root, policy.network)?;
    let tip = replay(&read.source, &policy, None, Some(&mirror), None)?;
    assemble(read, &policy, &tip, responses, &mirror)
}

fn assemble(
    read: &Read,
    policy: &StockDeploymentPolicyV1,
    tip: &Tip,
    responses: &[PathBuf],
    mirror: &Mirror,
) -> Result<()> {
    let (session, membership) = selection(read, &tip.block, policy.schema)?;
    let pending = tip.trust.prepare(
        &tip.verifier,
        &tip.proof,
        &membership,
        read.session,
        &session,
    )?;
    let mut collector = pending.collect_witnesses();
    let id = hex::encode(read.session.as_ref());
    let height = read.source.height;
    let original = format!("observation-{id}-{height}.stock");
    // A different valid quorum may be available on a retry. Revalidate
    // the first complete observation and preserve its immutable encoding.
    if let Some(prior) = mirror.dir.read_optional(&original, FRAME_LIMIT + 8)? {
        let (stored_height, bytes) = split(&prior)?;
        let stored: StockObservationV1 = decode(bytes)?;
        ensure!(
            stored_height == height
                && stored.session.encode() == session.encode()
                && stored.membership.encode() == membership.encode()
                && stored.responses.len() == collector.remaining(),
            "conflicting retained observation"
        );
        for response in &stored.responses {
            collector.accept(response)?;
        }
        collector.finish()?;
        return mirror.put(&format!("current-{id}.stock"), height, bytes, true);
    }
    let name = response_name(read);
    let mut frames = Vec::new();
    for dir in responses {
        let Ok(frame) = iroha_fs::read_regular(dir.join(&name), RESPONSE_LIMIT) else {
            continue;
        };
        if collector.accept(&frame).is_ok() {
            frames.push(frame.to_vec());
            if collector.remaining() == 0 {
                break;
            }
        }
    }
    collector.finish()?;
    let bytes = StockObservationV1 {
        session,
        membership,
        responses: frames,
    }
    .encode_frame()?;
    mirror.put(&original, height, &bytes, false)?;
    mirror.put(&format!("current-{id}.stock"), height, &bytes, true)
}

#[derive(Args)]
pub(super) struct Receipt {
    #[arg(long)]
    policy: PathBuf,
    #[arg(long)]
    mirror: PathBuf,
    #[arg(long,value_parser=parse_hash)]
    session: Hash,
    #[arg(long,value_parser=parse_hash)]
    transaction: Hash,
    /// Exact transaction execution height.
    #[arg(long)]
    height: u64,
    /// Earlier reviewed observation. Omit only for Open.
    #[arg(long)]
    prior: Option<u64>,
    /// Explicitly publish the previously reviewed row alongside this receipt.
    #[arg(long, requires = "prior")]
    publish_review: bool,
}

impl Receipt {
    pub(super) fn publish(self) -> Result<()> {
        let bytes = iroha_fs::read_regular(&self.policy, POLICY_LIMIT)?;
        let policy = commissioning::decode_policy(&bytes)?;
        ensure!(
            matches!(policy.schema, StockStatePolicyV1::Keyed(_))
                && (policy.first..=policy.last).contains(&self.height)
                && self
                    .prior
                    .is_none_or(|p| (policy.first..self.height).contains(&p)),
            "invalid Stock receipt interval"
        );
        // Only read immutable, height-addressed inputs. A cold verifier may
        // take longer than the freshness window for a new live observation.
        // Retain the same directory through final publication.
        let dir = OwnerDirectory::open(&self.mirror)?
            .open_private_child(hex::encode(policy.network.as_bytes()))?;
        let mut history = StockHistoryV1::new(&bytes, policy.network, None)?;
        let id = hex::encode(self.session.as_ref());
        let tx = hex::encode(self.transaction.as_ref());
        let observation =
            |height| retained(&dir, &format!("observation-{id}-{height}.stock"), height);
        let mut review = None;
        for h in 1..=self.height {
            let page = retained(&dir, &format!("history-{h}.stock"), h)?;
            ensure!(
                history.advance(&page, self.height)? == h,
                "unexpected decision height"
            );
            if Some(h) == self.prior {
                let prior = observation(h)?;
                history.review(&prior, self.session)?;
                if self.publish_review {
                    review = Some((h, prior));
                }
            }
        }
        let frame = observation(self.height)?;
        history.receipt(
            &frame,
            self.session,
            HashOf::from_untyped_unchecked(self.transaction),
            self.prior.is_none(),
        )?;
        // Only publish the exact bytes checked against this successful transaction.
        // A retry can complete the optional review without replacing the receipt.
        let bytes = framed(self.height, &frame)?;
        dir.revalidate()?;
        let lock = dir.open_ownership_lock(RECEIPT_LOCK)?;
        lock.try_lock().map_err(std::io::Error::from)?;
        dir.require_same_lock(RECEIPT_LOCK, &lock)?;
        immutable(&dir, &format!("receipt-{id}-{tx}.stock"), &bytes)?;
        if let Some((height, prior)) = review {
            immutable(
                &dir,
                &format!("review-{id}-{tx}.stock"),
                &framed(height, &prior)?,
            )?;
        }
        Ok(())
    }
}
