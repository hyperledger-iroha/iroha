//! Sustained settlements in the same two pools, over several rounds and advancing heads.
//!
//! Each spender keeps two encrypted wallets, one per business party, and one finality
//! verifier on its own validator. Rounds alternate received outputs and change, with a
//! positive sponsor reimbursement on the first leg and a zero cover on the second. Every
//! payment has its own authorizations and native proofs. At most one payment per spender is
//! outstanding, and a later round starts at a newly authenticated cut.
//!
//! A bundle counts once per pool, when the wallet has verified its receipt. One audited
//! payment that spends an already spent note is refused by every voter during the whole run,
//! and a restored wallet from before each spend cannot spend that note again. After the last
//! completion every replica must hold the frontiers rebuilt from the ordered receipts.
//!
//! These are exploratory measurements on one host, not registered release sessions.

use super::*;
use atomic_private_settlement_onecall::pool_reuse::{
    Keys, Store, wallet_directory, wallet_error_category,
};
use benchmark_one_call::route_metrics::RouteMetrics;
use iroha_data_model::nexus::{
    PrivateSettlementAuthorityCatalogV1, PrivateSettlementContextRequestV1,
};
use iroha_private_settlement::{
    PrivateSettlementBusinessTerms, PrivateSettlementReceiveKey,
    PrivateSettlementRestrictedOpening, PrivateSettlementWalletStorageError,
    RetainedPrivateSettlementContexts,
};
use std::sync::{Condvar, Mutex};

/// Proof bytes of one leg. A different length means another proof system or statement.
const LEG_PROOF_BYTES: u64 = 2_527_280;
/// Value that stays with the party which does not pay in the next round.
const REMAINDER: u128 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Activation,
    Received,
    Change,
}

impl Source {
    fn of(round: usize) -> Self {
        match round {
            0 => Self::Activation,
            round if round % 2 == 1 => Self::Received,
            _ => Self::Change,
        }
    }

    /// Output slot of the previous settlement that this payment spends.
    fn slot(self) -> Option<usize> {
        match self {
            Self::Activation => None,
            Self::Received => Some(0),
            Self::Change => Some(1),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Activation => "activation",
            Self::Received => "received",
            Self::Change => "change",
        }
    }
}

/// The party that pays in `round`. A recipient pays next with the note it received.
fn payer(round: usize) -> usize {
    (1..=round)
        .filter(|&round| Source::of(round) == Source::Received)
        .count()
        % 2
}

fn reimbursement(ordinal: usize) -> u128 {
    if ordinal == 0 { 5 } else { 0 }
}

/// Input value and payment amount of one leg. The last round leaves no change.
fn amounts(funded: u128, ordinal: usize, round: usize, rounds: usize) -> Result<(u128, u128)> {
    ensure!(round < rounds, "round outside the workload");
    let mut input = funded;
    for current in 0..=round {
        let available = input
            .checked_sub(reimbursement(ordinal))
            .filter(|available| *available > REMAINDER)
            .ok_or_else(|| eyre!("the funded note cannot carry this many rounds"))?;
        let next = (current + 1 < rounds).then(|| Source::of(current + 1));
        let amount = match next {
            None => available,
            Some(Source::Change) => REMAINDER,
            Some(_) => available - REMAINDER,
        };
        if current == round {
            return Ok((input, amount));
        }
        input = if next == Some(Source::Change) {
            available - amount
        } else {
            amount
        };
    }
    Err(eyre!("empty workload"))
}

/// Receipts in pool order, as each wallet publishes them after its own verification.
#[derive(Default)]
struct Board {
    settled: Mutex<BTreeMap<(u64, usize), PrivateSettlementReceiptV1>>,
    changed: Condvar,
    stopped: AtomicBool,
}

impl Board {
    /// `index` is the position of the Finalize carrier in the certified block.
    fn publish(
        &self,
        height: u64,
        index: usize,
        receipt: PrivateSettlementReceiptV1,
    ) -> Result<()> {
        let mut settled = self
            .settled
            .lock()
            .map_err(|_| eyre!("receipt board poisoned"))?;
        ensure!(
            receipt.finalized_height == height
                && !settled.contains_key(&(height, index))
                && !settled
                    .values()
                    .any(|other| other.manifest.bundle_id == receipt.manifest.bundle_id),
            "a settlement completed twice"
        );
        settled.insert((height, index), receipt);
        self.changed.notify_all();
        Ok(())
    }

    /// Every settlement through `height`. The certified pool epoch fixes how many exist.
    fn prefix(
        &self,
        height: u64,
        count: usize,
        deadline: Instant,
    ) -> Result<Vec<PrivateSettlementReceiptV1>> {
        let mut settled = self
            .settled
            .lock()
            .map_err(|_| eyre!("receipt board poisoned"))?;
        loop {
            let known = settled.range(..=(height, usize::MAX)).count();
            ensure!(known <= count, "more receipts than certified pool epochs");
            if known == count {
                return Ok(settled
                    .range(..=(height, usize::MAX))
                    .map(|(_, receipt)| receipt.clone())
                    .collect());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(
                !remaining.is_zero() && !self.stopped.load(Ordering::Relaxed),
                "the receipts of a certified cut did not arrive"
            );
            settled = self
                .changed
                .wait_timeout(settled, remaining.min(POLL_INTERVAL))
                .map_err(|_| eyre!("receipt board poisoned"))?
                .0;
        }
    }

    fn len(&self) -> Result<usize> {
        Ok(self
            .settled
            .lock()
            .map_err(|_| eyre!("receipt board poisoned"))?
            .len())
    }

    /// Stop every waiting spender. Returns whether this call was the first.
    fn stop(&self) -> bool {
        let first = !self.stopped.swap(true, Ordering::Relaxed);
        self.changed.notify_all();
        first
    }
}

/// One certified cut and the pool originals at exactly that height.
struct Cut {
    height: u64,
    tip: VerifiedSumeragiBlock,
    contexts: iroha_data_model::nexus::PrivateSettlementContextsProofV1,
    moved: MovedReads,
}

/// Context reads that failed after another block had replaced the selected cut. The slot
/// then selects a new cut. A failure at an unmoved tip ends the run instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct MovedReads {
    /// The node named the replaced cut as the reason.
    superseded: usize,
    /// Any other refusal, such as capacity.
    refused: usize,
}

impl MovedReads {
    fn count(&mut self, error: &eyre::Report) {
        if wallet_error_category(error) == "http_409" {
            self.superseded += 1;
        } else {
            self.refused += 1;
        }
    }
}

struct Shared<'a> {
    case: &'a LiveCase<'a>,
    pools: Vec<FundedPool>,
    governed: Vec<GovernedLeg>,
    selectors: PrivateSettlementContextRequestV1,
    board: Board,
    /// Last expiry that no other payment of the run uses.
    expiry: u64,
    rounds: usize,
    deadline: Instant,
}

/// Everything a spender needs after staging, and nothing that opens a note.
struct Staged {
    round: usize,
    manifest: AtomicPrivateSettlementV1,
    terms: Vec<PrivateSettlementBusinessTerms>,
    cut: Cut,
    cycle: Instant,
    cut_read: Duration,
    staged: Duration,
}

/// The wallet of a spent note as it was before the spend.
struct StaleBackup {
    store: Store,
    settlements: usize,
    commitments: Vec<PrivacyCommitmentV1>,
}

struct Spender<'a> {
    index: usize,
    client: Client,
    runtime: tokio::runtime::Runtime,
    chain: QualificationChain,
    directory: &'a std::path::Path,
    parties: [Store; 2],
    /// Recipient credentials per party that its next scan has to open.
    incoming: [Vec<Vec<Keys>>; 2],
    sponsor_keys: Vec<Vec<Keys>>,
    previous: Option<PrivateSettlementReceiptV1>,
    stale: Option<StaleBackup>,
    stale_refusals: usize,
}

/// Public measurements of one completed bundle.
struct Sample {
    spender: usize,
    round: usize,
    bundle: Hash,
    context_height: u64,
    registered_height: u64,
    finalized_height: u64,
    moved: MovedReads,
    completed: Duration,
    cycle: Duration,
    cut_read: Duration,
    staged: Duration,
    execution: PrivateBenchmarkExecution,
}

fn business_data(
    spender: usize,
    round: usize,
    funded: &[u128],
    rounds: usize,
) -> Result<Vec<PrivateSettlementLegPrivateData>> {
    let from = payer(round);
    funded
        .iter()
        .enumerate()
        .map(|(leg, &funded)| {
            let key = |party: usize| -> Result<KeyPair> {
                Ok(signing_key(u8::try_from(
                    0x21 + spender * 2 * POOLS + leg * 2 + party,
                )?))
            };
            Ok(PrivateSettlementLegPrivateData {
                payer: key(from)?,
                recipient: key(1 - from)?,
                amount: amounts(funded, leg, round, rounds)?.1,
                memo: format!("sustained-{spender}-{round}-{leg}").into_bytes(),
            })
        })
        .collect()
}

impl Shared<'_> {
    fn funded(&self) -> Result<Vec<u128>> {
        self.pools
            .iter()
            .enumerate()
            .map(|(ordinal, pool)| funding_input_amount(ordinal, &pool.data))
            .collect()
    }

    fn check(&self) -> Result<()> {
        ensure!(
            !self.board.stopped.load(Ordering::Relaxed) && Instant::now() < self.deadline,
            "the sustained run stopped"
        );
        Ok(())
    }
}

/// Scan both pools through `cut` and open the given outputs.
fn scan(
    shared: &Shared<'_>,
    store: &Store,
    cut: &Cut,
    history: &[PrivateSettlementReceiptV1],
    keys: &[Vec<Keys>],
) -> Result<Vec<usize>> {
    let network = shared.case.network.network_id();
    let schemas = native_world_schema_family_v1();
    let wallet = store.reopen()?;
    let mut spendable = Vec::with_capacity(POOLS);
    for (i, proof) in cut.contexts.contexts.iter().enumerate() {
        let selected = proof.verify(
            network,
            schemas.as_slice(),
            shared.selectors.pools[i],
            &cut.tip,
        )?;
        let pool = selected.pool_cut();
        let (start, funding): (usize, &[PrivacyCommitmentV1]) =
            match wallet.pool_cursor(network, pool.key())? {
                None => (0, &shared.pools[i].commitments),
                Some(cursor) => (usize::try_from(cursor.epoch - 1)?, &[]),
            };
        let missing = history
            .get(start..)
            .ok_or_else(|| eyre!("the wallet is ahead of the certified cut"))?;
        let keys = keys
            .get(i)
            .map(|keys| {
                keys.iter()
                    .map(Keys::borrow)
                    .collect::<Vec<PrivateSettlementReceiveKey<'_>>>()
            })
            .unwrap_or_default();
        let cursor = wallet.scan_pool(pool, &cut.tip, funding, missing, &keys)?;
        ensure!(
            cursor.height == cut.height
                && cursor.epoch == pool.pool().epoch
                && cursor.tree_size == pool.pool().tree_size,
            "the durable cursor differs from the certified cut"
        );
        spendable.push(cursor.spendable);
    }
    Ok(spendable)
}

impl Spender<'_> {
    /// Authenticate the current tip through this spender's validator, then read its pools.
    /// Only a tip that really moved allows another selection.
    fn read_cut(&mut self, shared: &Shared<'_>) -> Result<Cut> {
        let reader = self.client.client().with_request_deadline(shared.deadline);
        let schemas = native_world_schema_family_v1();
        let mut moved = MovedReads::default();
        loop {
            shared.check()?;
            let height = committed_height(&self.client)?;
            let tip = self.chain.block_at(self.client.client(), height)?;
            let read =
                self.runtime.block_on(
                    reader.get_private_settlement_context_async(
                        NonZeroU64::new(height)
                            .ok_or_else(|| eyre!("a cut needs a positive height"))?,
                        shared.selectors.clone(),
                    ),
                );
            match read {
                Ok(contexts) => {
                    contexts.verify(
                        self.chain.network_id,
                        schemas.as_slice(),
                        &shared.selectors,
                        &tip,
                    )?;
                    return Ok(Cut {
                        height,
                        tip,
                        contexts,
                        moved,
                    });
                }
                Err(error) => {
                    if committed_height(&self.client)? == height {
                        return Err(error);
                    }
                    moved.count(&error);
                }
            }
        }
    }

    /// A restored wallet from before the last spend catches up and finds the note spent.
    fn refuse_stale(
        &mut self,
        shared: &Shared<'_>,
        cut: &Cut,
        history: &[PrivateSettlementReceiptV1],
    ) -> Result<()> {
        let Some(stale) = self.stale.take() else {
            return Ok(());
        };
        ensure!(
            stale.settlements < history.len(),
            "the spend did not advance the pools"
        );
        let manifest = proof_manifest(
            shared.case.network.network_id(),
            cut.height,
            self.expiry(shared)?,
            &shared.governed,
        )?;
        let intent = manifest.proof_intent();
        let terms = business_terms(
            shared,
            &business_data(self.index, 0, &shared.funded()?, shared.rounds)?,
        );
        let schemas = native_world_schema_family_v1();
        for synced in [false, true] {
            if synced {
                scan(shared, &stale.store, cut, history, &[])?;
            }
            let wallet = stale.store.reopen()?;
            for (i, proof) in cut.contexts.contexts.iter().enumerate() {
                let selected = proof.verify(
                    intent.network_id,
                    schemas.as_slice(),
                    shared.selectors.pools[i],
                    &cut.tip,
                )?;
                let refused = wallet.stage_received(
                    selected.pool_cut(),
                    &cut.tip,
                    stale.commitments[i],
                    &intent,
                    u8::try_from(i)?,
                    &terms[i],
                    opening(&shared.governed[i]),
                    |_, _| Err(eyre!("a spent note reached the controller")),
                );
                ensure!(
                    matches!(
                        (&refused, synced),
                        (
                            Err(PrivateSettlementWalletStorageError::IncompleteHistory),
                            false
                        ) | (Err(PrivateSettlementWalletStorageError::Missing), true)
                    ),
                    "a restored wallet did not refuse the spent note"
                );
                self.stale_refusals += 1;
            }
        }
        Ok(())
    }

    // The intent has no nonce. Spenders that select the same cut sign distinct expiries.
    fn expiry(&self, shared: &Shared<'_>) -> Result<u64> {
        shared
            .expiry
            .checked_sub(u64::try_from(self.index)?)
            .ok_or_else(|| eyre!("expiry underflow"))
    }

    /// Select, sign and reserve the note of `round` at the current cut.
    fn stage(&mut self, shared: &Shared<'_>, round: usize) -> Result<Staged> {
        let cycle = Instant::now();
        let cut = self.read_cut(shared)?;
        let cut_read = cycle.elapsed();
        let network = self.chain.network_id;
        let schemas = native_world_schema_family_v1();
        let settlements = usize::try_from(cut.contexts.contexts[0].pool.pool.epoch - 1)?;
        let history = shared
            .board
            .prefix(cut.height, settlements, shared.deadline)?;
        self.refuse_stale(shared, &cut, &history)?;

        let from = payer(round);
        let source = Source::of(round);
        let incoming = std::mem::take(&mut self.incoming[from]);
        scan(shared, &self.parties[from], &cut, &history, &incoming)?;
        drop(incoming);
        let commitments = match source.slot() {
            None => None,
            Some(slot) => {
                let previous = self
                    .previous
                    .as_ref()
                    .ok_or_else(|| eyre!("no previous settlement to spend"))?;
                let commitments = previous
                    .legs
                    .iter()
                    .map(|leg| leg.delta.output_commitments[slot])
                    .collect::<Vec<_>>();
                self.stale = Some(StaleBackup {
                    store: self.parties[from]
                        .copy_to(self.directory.join(format!("stale-{}-{round}", self.index)))?,
                    settlements,
                    commitments: commitments.clone(),
                });
                Some(commitments)
            }
        };

        let manifest = proof_manifest(network, cut.height, self.expiry(shared)?, &shared.governed)?;
        let intent = manifest.proof_intent();
        let funded = shared.funded()?;
        let data = business_data(self.index, round, &funded, shared.rounds)?;
        let terms = business_terms(shared, &data);
        let wallet = self.parties[from].reopen()?;
        let mut received = Vec::with_capacity(POOLS);
        for (i, proof) in cut.contexts.contexts.iter().enumerate() {
            let ordinal = u8::try_from(i)?;
            let selected = proof.verify(
                network,
                schemas.as_slice(),
                shared.selectors.pools[i],
                &cut.tip,
            )?;
            selected.verify_intent(&intent, ordinal)?;
            let governed = &shared.governed[i];
            let [recipient, change, sponsor] =
                [Keys::generate(), Keys::generate(), Keys::generate()];
            let destinations = [recipient.address()?, change.address()?, sponsor.address()?];
            let (value, _) = amounts(funded[i], i, round, shared.rounds)?;
            if let Some(commitments) = &commitments {
                wallet.stage_received(
                    selected.pool_cut(),
                    &cut.tip,
                    commitments[i],
                    &intent,
                    ordinal,
                    &terms[i],
                    opening(governed),
                    |inputs, nullifiers| {
                        ensure!(
                            inputs.len() == 2
                                && inputs[0].active
                                && inputs[0].commitment == commitments[i]
                                && inputs[0].value == value
                                && !inputs[1].active
                                && inputs[1].value == 0,
                            "the wallet selected other notes"
                        );
                        wallet_input::sign_wallet_leg(
                            &intent,
                            i,
                            &governed.governance,
                            &data[i],
                            None,
                            Some(&destinations),
                            inputs,
                            nullifiers,
                        )
                    },
                )?;
            } else {
                let signed = shared.pools[i].authorize_note(
                    &intent,
                    i,
                    u8::try_from(self.index)?,
                    &data[i],
                    Some(&destinations),
                    selected.pool_cut().pool().root,
                )?;
                wallet.stage_authorized(&intent, ordinal, &terms[i], opening(governed), signed)?;
            }
            wallet.watch_outputs(&intent, ordinal, &[change.borrow()])?;
            received.push(vec![recipient]);
            self.sponsor_keys[i].push(sponsor);
        }
        // The recipient's own wallet opens these when it next scans.
        let to = &mut self.incoming[1 - from];
        if to.is_empty() {
            *to = received;
        } else {
            for (known, new) in to.iter_mut().zip(received) {
                known.extend(new);
            }
        }
        Ok(Staged {
            round,
            manifest,
            terms,
            cut,
            cycle,
            cut_read,
            staged: cycle.elapsed(),
        })
    }

    /// Prove, audit, register and finalize one staged payment and publish its receipt.
    fn settle(&mut self, shared: &Shared<'_>, staged: Staged, window: Instant) -> Result<Sample> {
        let network = shared.case.network;
        let started = Instant::now();
        let context_height = staged.cut.height;
        let case = benchmark_one_call::Case::from_staged_wallet(
            network,
            &self.client,
            shared.case.committees,
            &staged.manifest,
            None,
            self.parties[payer(staged.round)].reopen()?,
            staged.terms,
            tempfile::tempdir_in(network.env_dir())?,
            Some(benchmark_one_call::AuthenticatedCut {
                verifier: self.chain.verifier.clone(),
                contexts: RetainedPrivateSettlementContexts::new(
                    context_height,
                    shared.selectors.clone(),
                    staged.cut.contexts,
                ),
            }),
        )?
        .without_pending_reads();
        let execution = case.measure_member(
            network,
            &self.client,
            &shared.governed,
            shared.case.committees,
            started,
        )?;
        let completed = window.elapsed();
        let cycle = staged.cycle.elapsed();
        ensure!(
            execution.proof_bytes == LEG_PROOF_BYTES * u64::try_from(POOLS)?,
            "a payment settled without two native proofs"
        );
        let receipt = execution.receipt.clone();
        ensure!(
            receipt.manifest.proof_intent() == staged.manifest.proof_intent()
                && receipt.legs.len() == POOLS
        );
        let height = receipt.finalized_height;
        let reader = self.client.client();
        let block = self.chain.block_at(reader, height)?;
        let carrier = execution.submit.transaction.hash_as_entrypoint();
        let index = block
            .block()
            .network_input_hashes()
            .position(|input| input == carrier)
            .ok_or_else(|| eyre!("the Finalize carrier is not in its certified block"))?;
        let registered_height = self.chain.input_height(
            reader,
            height,
            HashOf::from_untyped_unchecked(Hash::prehashed(
                execution.fees.register.entrypoint_hash,
            )),
        )?;
        ensure!(
            context_height < registered_height && registered_height < height,
            "certified phases are out of order"
        );
        shared.board.publish(height, index, receipt.clone())?;
        self.previous = Some(receipt);
        Ok(Sample {
            spender: self.index,
            round: staged.round,
            bundle: staged.manifest.bundle_id,
            context_height,
            registered_height,
            finalized_height: height,
            moved: staged.cut.moved,
            completed,
            cycle,
            cut_read: staged.cut_read,
            staged: staged.staged,
            execution,
        })
    }
}

fn opening(governed: &GovernedLeg) -> PrivateSettlementRestrictedOpening {
    PrivateSettlementRestrictedOpening {
        governance: governed.governance.clone(),
        policy: governed.policy.clone(),
    }
}

fn business_terms(
    shared: &Shared<'_>,
    data: &[PrivateSettlementLegPrivateData],
) -> Vec<PrivateSettlementBusinessTerms> {
    data.iter()
        .zip(&shared.governed)
        .enumerate()
        .map(|(ordinal, (data, leg))| PrivateSettlementBusinessTerms {
            asset: leg.governance.body.asset_definition_id.clone(),
            payer: AccountId::new(data.payer.public_key().clone()),
            recipient: AccountId::new(data.recipient.public_key().clone()),
            amount: data.amount,
            reimbursement: reimbursement(ordinal),
            memo: data.memo.clone(),
        })
        .collect()
}

/// Completions can outrun one probe, so a run may join two rounds into one, but no more.
fn required_probes(rounds: usize) -> usize {
    rounds.saturating_sub(1).max(1)
}

/// Ends the conflict probe on every way out of the scope that waits for it.
struct Finish<'a>(&'a AtomicBool);

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Probe the conflicting payment after every full round of completions until the end.
/// The committee redacts its reason. The same-block case checks the typed `ReplayConflict`.
fn refuse_conflict(
    shared: &Shared<'_>,
    conflict: &FaultPreparedBundleV1,
    spenders: usize,
    done: &AtomicBool,
) -> Result<usize> {
    let mut probed = 0;
    let mut probes = 0;
    loop {
        let finished = done.load(Ordering::Relaxed);
        let completed = shared.board.len()?;
        let spent = spent_height(shared, conflict)?;
        if let Some(height) = spent
            && (completed >= probed + spenders || (finished && completed > probed))
        {
            probe_prepare_refusals(
                shared.case,
                conflict,
                height..=conflict.manifest.expiry_height,
            )?;
            probed = completed;
            probes += 1;
        }
        if finished {
            return Ok(probes);
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Height at which another payment consumed the conflict's first note.
fn spent_height(shared: &Shared<'_>, conflict: &FaultPreparedBundleV1) -> Result<Option<u64>> {
    let note = conflict.deltas[0].nullifiers[0];
    Ok(shared
        .board
        .settled
        .lock()
        .map_err(|_| eyre!("receipt board poisoned"))?
        .values()
        .find(|receipt| receipt.legs[0].delta.nullifiers.contains(&note))
        .map(|receipt| receipt.finalized_height))
}

struct Resources {
    server_cpu: f64,
    server_peak_rss: u64,
    client_cpu: f64,
}

struct Outcome {
    genesis: Hash,
    spenders: usize,
    rounds: usize,
    window: Duration,
    samples: Vec<Sample>,
    failures: Vec<(usize, &'static str, &'static str)>,
    probes: usize,
    stale_refusals: usize,
    resources: Resources,
    routes: RouteMetrics,
}

/// Completed bundles per second in each pool, over the whole window.
///
/// Every bundle settles one leg in each of the two pools, so it counts once per pool.
fn throughput(bundles: &[Hash], window: Duration) -> Result<f64> {
    ensure!(
        !bundles.is_empty()
            && bundles.iter().collect::<BTreeSet<_>>().len() == bundles.len()
            && !window.is_zero(),
        "throughput needs distinct completed bundles"
    );
    Ok(f64::from(u32::try_from(bundles.len())?) / window.as_secs_f64())
}

/// How many bundles each block registered or finalized.
fn per_block(heights: impl Iterator<Item = u64>) -> Vec<usize> {
    let mut blocks = BTreeMap::<u64, usize>::new();
    for height in heights {
        *blocks.entry(height).or_default() += 1;
    }
    blocks.into_values().collect()
}

impl Outcome {
    fn report(&self) -> Result<()> {
        let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
        for s in &self.samples {
            let e = &s.execution;
            println!(
                "APS_SUSTAINED_BUNDLE_V1 spender={} round={} source={} context_height={} superseded={} refused_reads={} \
                 registered_height={} finalized_height={} completed_ms={:.3} cycle_ms={:.3} cut_ms={:.3} staged_ms={:.3} \
                 proof_ms={:.3} availability_ms={:.3} audit_ms={:.3} proof_read_ms={:.3} prepare_ms={:.3} \
                 register_ms={:.3} commit_ms={:.3} finalize_ms={:.3} operation_ms={:.3}",
                s.spender,
                s.round,
                Source::of(s.round).label(),
                s.context_height,
                s.moved.superseded,
                s.moved.refused,
                s.registered_height,
                s.finalized_height,
                ms(s.completed),
                ms(s.cycle),
                ms(s.cut_read),
                ms(s.staged),
                e.proof_generation,
                e.restricted_upload_availability,
                e.auditor_response,
                e.committee_verification,
                e.prepare,
                e.prepare_registration,
                e.commit,
                e.global_finality,
                e.end_to_end,
            );
        }
        for (spender, phase, category) in &self.failures {
            println!(
                "APS_SUSTAINED_FAILURE_V1 spender={spender} phase={phase} category={category}"
            );
        }
        let genesis: &[u8; Hash::LENGTH] = self.genesis.as_ref();
        let bundles = self.samples.iter().map(|s| s.bundle).collect::<Vec<_>>();
        // A stalled spender shortens the window of the others, so a failed run has no rate.
        let rate = if self.failures.is_empty() {
            throughput(&bundles, self.window)?
        } else {
            0.0
        };
        println!(
            "APS_SUSTAINED_V1 genesis={} cadence_ms={} pools={POOLS} spenders={} rounds={} completed={} failed={} \
             window_ms={:.3} bundles_per_second_per_pool={rate:.6} registrations_per_block={:?} finalizations_per_block={:?} \
             conflict_probes={} stale_refusals={}",
            hex::encode(genesis),
            REAL_PROCESS_BENCHMARK_BLOCK_CADENCE.as_millis(),
            self.spenders,
            self.rounds,
            self.samples.len(),
            self.failures.len(),
            ms(self.window),
            per_block(self.samples.iter().map(|s| s.registered_height)),
            per_block(self.samples.iter().map(|s| s.finalized_height)),
            self.probes,
            self.stale_refusals,
        );
        let r = &self.resources;
        println!(
            "APS_SUSTAINED_RESOURCES_V1 server_cpu_seconds={:.2} server_peak_rss_bytes={} client_cpu_seconds={:.2}",
            r.server_cpu, r.server_peak_rss, r.client_cpu,
        );
        for line in self.routes.report("sustained") {
            println!("{line}");
        }
        ensure!(
            self.failures.is_empty() && self.samples.len() == self.spenders * self.rounds,
            "the sustained run did not complete every payment"
        );
        ensure!(
            self.probes >= required_probes(self.rounds)
                && self.stale_refusals == (self.rounds - 1) * self.spenders * POOLS * 2,
            "conflicting spends were not refused in every round"
        );
        Ok(())
    }
}

/// Verify the idle final cut on every replica, then replay every signed Finalize carrier.
fn check_final_state(
    shared: &Shared<'_>,
    chain: &mut QualificationChain,
    conflict: &FaultPreparedBundleV1,
    activation: &[ProofManagedFrontierPartsV1],
    samples: &[Sample],
    opening_balance: &Quantity,
) -> Result<VerifiedSumeragiBlock> {
    let case = shared.case;
    let height = samples
        .iter()
        .map(|s| s.finalized_height)
        .max()
        .ok_or_else(|| eyre!("nothing settled"))?;
    for sample in samples {
        ensure!(
            wait_for_identical_receipt(case.network, sample.bundle)? == sample.execution.receipt,
            "a replica holds another receipt"
        );
    }
    let block = chain.block_at(case.sponsor.client(), height)?;
    let receipts = shared
        .board
        .prefix(height, samples.len(), shared.deadline)?;
    let entries = check_replica_cut(case, &block, activation, conflict, 0, &receipts, None)?;
    ensure!(entries.is_empty(), "a settled bundle kept a lock");
    let balance = sponsor_nexus_fee_balance(case.sponsor)?;
    ensure_exact_private_settlement_carrier_fees(
        opening_balance,
        &balance,
        u32::try_from(samples.len() * 2)?,
        "sustained registrations and finalizations",
    )?;
    for sample in samples {
        let request = &sample.execution.submit;
        let reply = case
            .sponsor
            .client()
            .submit_private_settlement_bundle_v1(request)?;
        ensure_finalized_retry_acknowledgment(
            &reply,
            sample.bundle,
            Hash::from(request.transaction.hash()),
            height,
            sample.execution.receipt.manifest.expiry_height,
        )?;
    }
    // A repeated effect would need another block. Allow several complete cadences for one.
    thread::sleep(REAL_PROCESS_BENCHMARK_BLOCK_CADENCE * 5);
    check_replica_cut(case, &block, activation, conflict, 0, &receipts, None)?;
    ensure!(
        sponsor_nexus_fee_balance(case.sponsor)? == balance,
        "a replayed Finalize was charged"
    );
    Ok(block)
}

/// Every party and the sponsor end with exactly the notes the workload leaves them.
fn check_final_wallets(
    shared: &Shared<'_>,
    spenders: &mut [Spender<'_>],
    directory: &std::path::Path,
) -> Result<()> {
    let total = shared.board.len()?;
    let mut sponsor_keys = (0..POOLS).map(|_| Vec::new()).collect::<Vec<Vec<Keys>>>();
    let mut last = None;
    for spender in spenders {
        let cut = spender.read_cut(shared)?;
        let history = shared.board.prefix(cut.height, total, shared.deadline)?;
        spender.refuse_stale(shared, &cut, &history)?;
        let mut spendable = vec![0; POOLS];
        for party in 0..2 {
            let keys = std::mem::take(&mut spender.incoming[party]);
            let found = scan(shared, &spender.parties[party], &cut, &history, &keys)?;
            for (sum, found) in spendable.iter_mut().zip(found) {
                *sum += found;
            }
        }
        ensure!(
            spendable.iter().all(|&count| count == shared.rounds),
            "the parties hold an unexpected number of spendable notes"
        );
        for (all, keys) in sponsor_keys
            .iter_mut()
            .zip(std::mem::take(&mut spender.sponsor_keys))
        {
            all.extend(keys);
        }
        last = Some((cut, history));
    }
    let (cut, history) = last.ok_or_else(|| eyre!("no spender"))?;
    // Zero covers on the second pool open with their keys and hold no spendable value.
    let sponsor = Store::new(directory.join("sponsor"));
    let found = scan(shared, &sponsor, &cut, &history, &sponsor_keys)?;
    ensure!(
        found == [total, 0],
        "the sponsor did not receive one positive reimbursement per bundle"
    );
    Ok(())
}

fn run(
    case: &LiveCase<'_>,
    routes: &[PrivateSettlementRouteV1],
    spenders: usize,
    rounds: usize,
) -> Result<Outcome> {
    ensure!(
        (1..=usize::from(WINNERS)).contains(&spenders) && rounds > 1,
        "unsupported sustained workload"
    );
    let mut chain = QualificationChain::new(case.network)?;
    // Activate both pools and audit the conflicting payment before the measured window.
    let (_, mut conflicts, activation) =
        prepare_funded_bundles(case, &mut chain, routes, WINNERS..=WINNERS, None)?;
    let conflict = conflicts
        .pop()
        .filter(|_| conflicts.is_empty())
        .ok_or_else(|| eyre!("expected one conflicting payment"))?;
    let governed = conflict
        .prepared
        .iter()
        .map(|leg| leg.governed.clone())
        .collect::<Vec<_>>();
    let pools = governed
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, leg)| FundedPool::new(case.network.network_id(), i, leg))
        .collect::<Result<Vec<_>>>()?;
    let directory = wallet_directory(case.network.env_dir())?;
    let shared = Shared {
        case,
        selectors: PrivateSettlementContextRequestV1 {
            pools: pools.iter().map(FundedPool::key).collect(),
        },
        pools,
        governed,
        board: Board::default(),
        expiry: conflict
            .manifest
            .expiry_height
            .checked_sub(1)
            .ok_or_else(|| eyre!("expiry underflow"))?,
        rounds,
        deadline: Instant::now() + FINALITY_TIMEOUT * u32::try_from(rounds)?,
    };
    let mut slots = (0..spenders)
        .map(|index| {
            let path = |party: &str| Store::new(directory.path().join(format!("{index}-{party}")));
            Ok(Spender {
                index,
                client: process_peer(case.network, index).client(),
                runtime: tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?,
                chain: QualificationChain::new(case.network)?,
                directory: directory.path(),
                parties: [path("a"), path("b")],
                incoming: [Vec::new(), Vec::new()],
                sponsor_keys: (0..POOLS).map(|_| Vec::new()).collect(),
                previous: None,
                stale: None,
                stale_refusals: 0,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let servers = case
        .network
        .all_peers()
        .map(|peer| {
            case.runtime
                .block_on(peer.process_id())
                .ok_or_else(|| eyre!("missing validator process"))
        })
        .collect::<Result<Vec<_>>>()?;
    let opening_balance = sponsor_nexus_fee_balance(case.sponsor)?;
    let routes = RouteMetrics::read(case.network, case.runtime)?;
    let before = sample_process_resources(&servers)?;
    let client_before = sample_process_resources(&[std::process::id()])?;
    let sampler = ProcessResourceSampler::start(servers.clone(), before.rss_bytes)?;

    let window = Instant::now();
    // The first payments spend activation notes, whose paths belong to the first epoch.
    // Reserve all of them before any payment can append to the pools.
    let first = slots
        .iter_mut()
        .map(|slot| slot.stage(&shared, 0))
        .collect::<Result<Vec<_>>>()?;
    let done = AtomicBool::new(false);
    let (results, probes) = thread::scope(|scope| -> Result<_> {
        let (shared, conflict, done) = (&shared, &conflict, &done);
        let probes = thread::Builder::new()
            .stack_size(TEST_STACK_BYTES)
            .spawn_scoped(scope, move || {
                refuse_conflict(shared, conflict, spenders, done).inspect_err(|_| {
                    shared.board.stop();
                })
            })?;
        let finish = Finish(done);
        let mut workers = Vec::new();
        for (slot, first) in slots.iter_mut().zip(first) {
            workers.push(
                thread::Builder::new()
                    .name(format!("sustained-{}", slot.index))
                    .stack_size(TEST_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        let mut samples = Vec::with_capacity(shared.rounds);
                        let mut next = Some(first);
                        let mut phase = "settle";
                        let result = (0..shared.rounds).try_for_each(|round| {
                            let staged = match next.take() {
                                Some(staged) => staged,
                                None => {
                                    phase = "stage";
                                    slot.stage(shared, round)?
                                }
                            };
                            phase = "settle";
                            samples.push(slot.settle(shared, staged, window)?);
                            shared.check()
                        });
                        // Name the first failure. The others only stopped because of it.
                        let result = result.map_err(|error| {
                            if shared.board.stop() {
                                (phase, wallet_error_category(&error))
                            } else {
                                (phase, "stopped")
                            }
                        });
                        (samples, result)
                    })?,
            );
        }
        let results = workers
            .into_iter()
            .map(|worker| worker.join().map_err(|_| eyre!("a spender panicked")))
            .collect::<Vec<_>>();
        drop(finish);
        let probes = probes
            .join()
            .map_err(|_| eyre!("the conflict probe panicked"))?;
        Ok((results.into_iter().collect::<Result<Vec<_>>>()?, probes))
    })?;
    let mut samples = Vec::new();
    let mut failures = Vec::new();
    for (index, (completed, result)) in results.into_iter().enumerate() {
        samples.extend(completed);
        if let Err((phase, category)) = result {
            failures.push((index, phase, category));
        }
    }
    // The window ends at the last verified receipt, before any independent check.
    let elapsed = samples
        .iter()
        .map(|s| s.completed)
        .max()
        .unwrap_or_else(|| window.elapsed());
    let after = sample_process_resources(&servers)?;
    let client_after = sample_process_resources(&[std::process::id()])?;
    let resources = Resources {
        server_cpu: after.cpu_seconds - before.cpu_seconds,
        server_peak_rss: sampler.finish(after.rss_bytes)?,
        client_cpu: client_after.cpu_seconds - client_before.cpu_seconds,
    };
    let routes = RouteMetrics::read(case.network, case.runtime)?.since(&routes)?;
    let probes = probes?;
    if failures.is_empty() {
        check_final_state(
            &shared,
            &mut chain,
            &conflict,
            &activation,
            &samples,
            &opening_balance,
        )?;
        check_final_wallets(&shared, &mut slots, directory.path())?;
    }
    Ok(Outcome {
        genesis: case.network.genesis().0.hash().into(),
        spenders,
        rounds,
        window: elapsed,
        samples,
        failures,
        probes,
        stale_refusals: slots.iter().map(|slot| slot.stale_refusals).sum(),
        resources,
        routes,
    })
}

fn run_sustained(name: &'static str, spenders: usize, rounds: usize) -> Result<()> {
    run_pool_case_with(
        |shape| {
            // Keep each leader's measured execution time, queue depth and input limit.
            let builder =
                localnet_builder_with_cadence(shape, REAL_PROCESS_BENCHMARK_BLOCK_CADENCE)
                    .with_config_layer(|layer| {
                        layer.write(
                            ["logger", "filter"],
                            "iroha_torii::queue_plan_admission=debug,\
                         iroha_core::sumeragi::executor=debug,\
                         iroha_core::private_settlement=debug",
                        );
                    });
            Ok((builder, ()))
        },
        name,
        move |case, routes, ()| run(case, routes, spenders, rounds),
    )?
    .report()
}

#[test]
#[ignore = "exploratory: four spenders settle sixteen bundles in the same two pools"]
fn sustained_same_pool_spenders() -> Result<()> {
    run_sustained("sustained_same_pool_spenders", 4, 4)
}

#[test]
#[ignore = "exploratory: one spender settles four bundles in the same two pools"]
fn sustained_same_pool_single_spender() -> Result<()> {
    run_sustained("sustained_same_pool_single_spender", 1, 4)
}

#[test]
fn rounds_alternate_received_and_change_notes_and_conserve_value() -> Result<()> {
    assert_eq!(
        (0..5).map(Source::of).collect::<Vec<_>>(),
        [
            Source::Activation,
            Source::Received,
            Source::Change,
            Source::Received,
            Source::Change
        ]
    );
    // The recipient of round r pays round r + 1 only when that round spends a received note.
    assert_eq!((0..6).map(payer).collect::<Vec<_>>(), [0, 1, 1, 0, 0, 1]);
    for (leg, funded) in [(0, 54), (1, 50)] {
        for rounds in 2..=6 {
            let mut retained = 0;
            let mut paid = 0;
            for round in 0..rounds {
                let (input, amount) = amounts(funded, leg, round, rounds)?;
                let change = input - amount - reimbursement(leg);
                paid += reimbursement(leg);
                assert!(amount > 0);
                if round + 1 == rounds {
                    assert_eq!(change, 0);
                    retained += amount;
                } else {
                    let (next, _) = amounts(funded, leg, round + 1, rounds)?;
                    let (spent, kept) = match Source::of(round + 1) {
                        Source::Received => (amount, change),
                        _ => (change, amount),
                    };
                    assert_eq!((next, kept), (spent, REMAINDER));
                    retained += kept;
                }
            }
            assert_eq!(retained + paid, funded);
        }
    }
    assert!(amounts(54, 0, 2, 2).is_err());
    assert!(amounts(7, 0, 0, 2).is_err());
    assert!(amounts(54, 0, 9, 10).is_err());
    Ok(())
}

#[test]
fn business_parties_are_distinct_and_only_swap_roles() -> Result<()> {
    let funded = [54, 50];
    let mut accounts = BTreeSet::new();
    for spender in 0..usize::from(WINNERS) {
        let first = business_data(spender, 0, &funded, 4)?;
        let second = business_data(spender, 1, &funded, 4)?;
        assert_eq!(first.len(), POOLS);
        for (first, second) in first.iter().zip(&second) {
            assert_eq!(first.payer.public_key(), second.recipient.public_key());
            assert_eq!(first.recipient.public_key(), second.payer.public_key());
            for key in [&first.payer, &first.recipient] {
                assert!(accounts.insert(key.public_key().clone()));
                assert_ne!(key.public_key(), ALICE_KEYPAIR.public_key());
            }
        }
    }
    assert_eq!(accounts.len(), usize::from(WINNERS) * POOLS * 2);
    Ok(())
}

#[test]
fn only_a_named_replacement_counts_as_a_superseded_cut() {
    let mut moved = MovedReads::default();
    for status in [409, 429, 503] {
        let status = reqwest::StatusCode::from_u16(status).unwrap();
        moved.count(&eyre!(iroha::client::NativeReadHttpError::new(status)));
    }
    moved.count(&eyre!("409"));
    assert_eq!(
        moved,
        MovedReads {
            superseded: 1,
            refused: 3
        }
    );
}

#[test]
fn an_early_return_ends_the_conflict_probe() {
    let done = AtomicBool::new(false);
    let early = || -> Result<()> {
        let _finish = Finish(&done);
        Err(eyre!("a spender did not start"))
    };
    assert!(early().is_err());
    assert!(done.load(Ordering::Relaxed));
    assert_eq!([1, 2, 4].map(required_probes), [1, 1, 3]);
}

#[test]
fn a_bundle_counts_once_per_pool_and_blocks_keep_their_batches() -> Result<()> {
    let bundles = (1..=4).map(hash).collect::<Vec<_>>();
    assert!((throughput(&bundles, Duration::from_secs(8))? - 0.5).abs() < f64::EPSILON);
    let mut repeated = bundles.clone();
    repeated.push(bundles[0]);
    assert!(throughput(&repeated, Duration::from_secs(8)).is_err());
    assert!(throughput(&bundles, Duration::ZERO).is_err());
    assert!(throughput(&[], Duration::from_secs(1)).is_err());
    assert_eq!(per_block([9, 7, 9, 9, 12].into_iter()), [1, 3, 1]);
    assert!(per_block(std::iter::empty()).is_empty());
    Ok(())
}

#[test]
fn the_receipt_board_returns_exact_ordered_prefixes() -> Result<()> {
    // Structural rows only. The network case publishes verified receipts.
    let (manifest, _) = component_fixture_v1(18)?;
    let board = Board::default();
    let receipt = |finalized_height: u64, id: u8| {
        let mut manifest = manifest.clone();
        manifest.bundle_id = hash(id);
        PrivateSettlementReceiptV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            manifest,
            authority_catalog: PrivateSettlementAuthorityCatalogV1 {
                rosters: Vec::new(),
                leg_roster_indices: Vec::new(),
            },
            legs: Vec::new(),
            finalized_height,
        }
    };
    let soon = || Instant::now() + Duration::from_millis(20);
    board.publish(9, 1, receipt(9, 3))?;
    board.publish(9, 0, receipt(9, 2))?;
    board.publish(7, 4, receipt(7, 1))?;
    let ids = |height, count| -> Result<Vec<Hash>> {
        Ok(board
            .prefix(height, count, soon())?
            .iter()
            .map(|r| r.manifest.bundle_id)
            .collect())
    };
    assert_eq!(ids(9, 3)?, [hash(1), hash(2), hash(3)]);
    assert_eq!(ids(8, 1)?, [hash(1)]);
    assert!(ids(6, 0)?.is_empty());
    assert!(ids(9, 2).is_err(), "a receipt beyond the certified epoch");
    assert!(ids(9, 4).is_err(), "a missing receipt is not skipped");
    assert!(board.publish(9, 1, receipt(9, 4)).is_err());
    assert_eq!(
        ids(9, 3)?,
        [hash(1), hash(2), hash(3)],
        "a refused receipt replaces nothing"
    );
    assert!(board.publish(11, 0, receipt(11, 3)).is_err());
    assert!(board.publish(11, 0, receipt(12, 5)).is_err());
    assert_eq!(board.len()?, 3);
    let late = thread::scope(|scope| {
        let reader = scope.spawn(|| board.prefix(10, 4, Instant::now() + FINALITY_TIMEOUT));
        board.publish(10, 0, receipt(10, 6))?;
        reader.join().map_err(|_| eyre!("reader panicked"))?
    })?;
    assert_eq!(late.len(), 4);
    assert!(board.stop() && !board.stop());
    assert!(
        board
            .prefix(10, 5, Instant::now() + FINALITY_TIMEOUT)
            .is_err()
    );
    Ok(())
}
