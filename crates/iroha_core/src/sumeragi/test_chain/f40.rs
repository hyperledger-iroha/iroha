//! Offline storage for a deterministic Core prefix on four disposable daemon stores.
//!
//! Run only while the daemons are stopped. The prefix owns each simulated device until
//! handoff. Intermediate record writes replace its in-memory bytes. Only the final image
//! crosses the physical record barrier. Every body uses the native file representation
//! and must survive a complete authenticated read from a newly opened store.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use eyre::{Result, ensure, eyre};
use iroha_allocation::AllocationBudget;
use iroha_crypto::KeyPair;
use iroha_data_model::{
    block::SignedBlock,
    isi::SetParameter,
    parameter::{Parameter, system::SumeragiParameter},
    sumeragi_finality::{
        ConsensusSchedule, FinalityValidator, SumeragiFinalityProof, SumeragiFinalityVerifier,
        authenticated_genesis,
    },
    transaction::Executable,
};
use iroha_fs::OwnerDirectory;
use iroha_sumeragi::{
    api::CustodyClass,
    availability::{AvailabilitySource, AvailableBody},
    crypto::{Crypto, Signer as _, Verifier},
    safety::{RecordState, SafetyRecord, read_record},
    topology::Topology,
    types::{Hash32, HeightConfig, PublicKey},
};
use rayon::prelude::*;

use crate::sumeragi::{
    bodies::{BodyLimits, FileBodyStore},
    body_read::{BodyReadPoll, BodyReader},
    body_record::PreparedBodyWrite,
    crypto::{BlsCrypto, KeyPairSigner},
    driver::{
        custody::{BodyLedger, MAX_STORED_BODIES, RESERVE_RECORDS, record_bound},
        traits::{BodyStore, LogEntry, RecordStore},
    },
    durable_artifact,
    records::{FileRecordStore, NoFaults},
    startup::{GENESIS_HEIGHT, core_hash_of},
};

/// Deterministic preconditioning of the four stores before daemon restart.
pub mod prefix;

const HEIGHT: u64 = GENESIS_HEIGHT + 1;
/// Ordinary proposal capacity on a production store, retaining the certified reserve.
pub const FRESH_SLOTS: usize = MAX_STORED_BODIES - RESERVE_RECORDS as usize;

/// Signed genesis authority for the first ordinary height.
#[derive(Clone)]
pub struct Source {
    /// Global consensus instance derived from the trusted genesis and chain label.
    pub instance: Hash32,
    /// First ordinary height's exact committee, epoch, layout and parameters.
    pub config: HeightConfig,
    /// Required parent block hash.
    pub genesis_hash: Hash32,
    /// Result from this disposable network's executed genesis frame.
    pub genesis_result: Hash32,
    /// Explicit signed leader demotion window.
    pub window: u64,
    /// Leader order before there is any committed demotion history.
    pub topology: Topology,
    /// Native implementation with the signed committee's proofs admitted.
    pub crypto: Arc<BlsCrypto>,
    validators: Vec<FinalityValidator>,
}

/// Independently measured production store contents at the handoff to a daemon.
#[derive(Debug)]
pub struct Inventory {
    /// First ordinary height, still unapplied.
    pub height: u64,
    /// All verified files, including any already present before preconditioning.
    pub hashes: BTreeSet<Hash32>,
    /// Files present before the simulated prefix.
    pub originals: BTreeSet<Hash32>,
    /// Eight evenly spaced original files for non-mutating observations during restart.
    pub probes: Vec<PathBuf>,
    /// Total size of the verified body records.
    pub bytes: u64,
    /// Greatest reserved proposal or Prepare view at this height, if any.
    pub signing_ceiling: Option<u64>,
}

/// One offline validator. The prefix must route this Core's unmodified persistence actions
/// here and keep this allocation pool for all of its availability workers.
pub struct Peer {
    /// Installed validator identity.
    pub key: PublicKey,
    /// Original validator signer.
    pub signer: Arc<KeyPairSigner>,
    /// Device's availability allocation pool.
    pub budget: AllocationBudget,
    /// Latest simulated record or the original daemon record before the first action.
    pub record: SafetyRecord,
    /// Exact canonical encoding of that record.
    pub record_bytes: Vec<u8>,
    /// Installed physical record store, unchanged until the handoff.
    pub records: FileRecordStore,
    original_record: Vec<u8>,
    source: Source,
    root: PathBuf,
    directory: OwnerDirectory,
    display: PathBuf,
    ledger: BodyLedger,
    originals: BTreeSet<Hash32>,
    sizes: BTreeMap<Hash32, u64>,
}

impl Source {
    /// Read the authenticated committee and every configuration value from signed genesis.
    /// Supply the result-bearing frame from a trusted local daemon. Genesis signatures alone
    /// do not attest execution. The harness must independently compare the daemon results.
    ///
    /// # Errors
    /// Rejects an unauthenticated genesis, absent parameters or an unexpected committee.
    pub fn from_genesis(genesis: &SignedBlock, chain_id: &str) -> Result<Self> {
        let proposal = genesis
            .canonical_resultless_proposal()
            .map_err(|error| eyre!("original genesis proposal: {error}"))?;
        let epoch = authenticated_genesis(&proposal)?.into_parts().0;
        let validators: Vec<_> = epoch
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect();
        let mut owner = SumeragiFinalityVerifier::new(&proposal, chain_id, validators.clone())?;
        let verified = owner.verify(&SumeragiFinalityProof {
            block_header: genesis.header(),
            block_wire: genesis
                .encode_wire()
                .map_err(|error| eyre!("genesis frame: {error}"))?,
            committee: validators.clone(),
        })?;
        let genesis_result = verified.result();
        let instance = owner.instance();
        let schedule = ConsensusSchedule::from_genesis_outcome(&verified.commitment().schedule)?;
        let next = schedule.ready(HEIGHT)?;
        ensure!(
            next.epoch == epoch && next.params == owner.initial_chain_parameters()?,
            "executed schedule differs from signed genesis"
        );
        let config = next.height_config()?;
        ensure!(
            config == schedule.ready(HEIGHT + 1)?.height_config()?,
            "the prefix requires two matching ready genesis slots"
        );
        ensure!(
            config.committee.n() == 4 && config.committee.q() == 3,
            "F40 needs four validators"
        );
        let crypto = Arc::new(Self::admitted(&validators, &config)?);

        // initial_chain_parameters checks that each parameter occurs exactly once, but the
        // lag-two ChainParamsRecord deliberately omits this genesis-only topology input.
        let mut window = None;
        for transaction in genesis.external_transactions() {
            let Executable::Instructions(instructions) = transaction.instructions() else {
                eyre::bail!("genesis lacks explicit instructions")
            };
            for instruction in instructions {
                if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
                    && let Parameter::Sumeragi(SumeragiParameter::DemotionWindow(value)) =
                        set.inner()
                {
                    window = Some(value.get());
                }
            }
        }
        let window = window.ok_or_else(|| eyre!("missing signed demotion window"))?;
        let topology = Topology::compute(
            &*crypto,
            &instance,
            &config.epoch,
            &config.committee,
            HEIGHT,
            GENESIS_HEIGHT,
            window,
            &[],
        );
        Ok(Self {
            instance,
            config,
            genesis_hash: core_hash_of(genesis),
            genesis_result,
            window,
            topology,
            crypto,
            validators,
        })
    }

    fn admitted(validators: &[FinalityValidator], config: &HeightConfig) -> Result<BlsCrypto> {
        let crypto = BlsCrypto::new();
        let admitted = crypto
            .admit_committee(
                validators
                    .iter()
                    .map(|member| (&member.public_key, member.proof_of_possession.as_slice())),
            )
            .map_err(|(index, error)| eyre!("committee member {index}: {error}"))?;
        ensure!(
            admitted == config.committee.members(),
            "signed committee order differs"
        );
        Ok(crypto)
    }

    /// Give one Core its own native crypto owner under the identical signed committee.
    ///
    /// # Panics
    /// If the caller changed the authenticated configuration after construction.
    #[must_use]
    pub fn boxed_crypto(&self) -> Box<dyn Crypto> {
        Box::new(Self::admitted(&self.validators, &self.config).expect("prevalidated committee"))
    }

    fn open_records(
        &self,
        records_dir: &Path,
        installation_log: &Path,
        key: &PublicKey,
    ) -> Result<(FileRecordStore, SafetyRecord, Vec<u8>)> {
        ensure!(self.crypto.is_admitted(key), "unregistered validator");
        ensure!(
            records_dir.is_dir() && installation_log.is_file(),
            "missing daemon installation"
        );
        let records = FileRecordStore::open(records_dir, installation_log)?;
        records.check_signing_key(key)?;
        let id = records
            .store_id()?
            .ok_or_else(|| eyre!("missing daemon store id"))?;
        let log = records.log()?;
        ensure!(
            log.last().is_some_and(|entry| entry.store_id() == id)
                && log
                    .iter()
                    .any(|entry| matches!(entry, LogEntry::Key { key: k, .. } if k == key))
                && log.iter().any(|entry| matches!(entry, LogEntry::Instance {
                    instance, key: k, ..
                } if *instance == self.instance && k == key)),
            "unexpected daemon installation log"
        );
        let state = records.load(&self.instance, key)?;
        let record = read_record(&*self.crypto, &self.instance, key, &state)?
            .ok_or_else(|| eyre!("missing original daemon record"))?;
        let RecordState::Present(bytes) = state else {
            eyre::bail!("missing record bytes")
        };
        Ok((records, record, bytes))
    }

    /// Check the installed record's provenance and original signatures after stopping a daemon.
    ///
    /// # Errors
    /// Rejects a missing or foreign installation and any record that fails the Core reader.
    pub fn read_record(
        &self,
        records_dir: &Path,
        installation_log: &Path,
        key_pair: &KeyPair,
    ) -> Result<SafetyRecord> {
        let signer = KeyPairSigner::new(key_pair)?;
        Ok(self
            .open_records(records_dir, installation_log, signer.public_key())?
            .1)
    }

    fn files(&self, root: &Path, budget: &AllocationBudget) -> Result<FileBodyStore> {
        Ok(FileBodyStore::open(
            root,
            &self.instance,
            self.crypto.clone(),
            BodyLimits::default(),
            budget.clone(),
        )?)
    }

    /// Inspect live body records as (height, block hash, file length) after daemon shutdown.
    /// Supply the same root that the daemon passes to FileBodyStore, above the bodies directory.
    ///
    /// # Errors
    /// Fails on missing instance directories or any storage error.
    pub fn stored(&self, bodies_dir: &Path) -> Result<Vec<(u64, Hash32, u64)>> {
        ensure!(
            bodies_dir
                .join("bodies")
                .join(hex::encode(self.instance.0))
                .is_dir(),
            "missing body store"
        );
        Ok(self
            .files(bodies_dir, &AllocationBudget::new(1 << 30))?
            .stored()?)
    }

    /// Acquire the stopped validator's genuine record, signer, and original file inventory.
    /// Supply the root above the daemon's bodies directory.
    ///
    /// # Errors
    /// Rejects a mismatched key, installation, record, height, inventory or filesystem error.
    pub fn open_peer(
        &self,
        records_dir: &Path,
        installation_log: &Path,
        bodies_dir: &Path,
        key_pair: &KeyPair,
    ) -> Result<Peer> {
        let signer = Arc::new(KeyPairSigner::new(key_pair)?);
        let key = signer.public_key().clone();
        let (records, record, record_bytes) =
            self.open_records(records_dir, installation_log, &key)?;
        ensure!(
            record.height == GENESIS_HEIGHT
                || (record.height == HEIGHT && record.epoch == self.config.epoch.id),
            "daemon is beyond the genesis prefix or in the wrong epoch"
        );
        let budget = AllocationBudget::new(1 << 30);
        let files = self.files(bodies_dir, &budget)?;
        let custody = files.custody()?;
        let mut sizes = BTreeMap::new();
        for &(height, hash, bytes) in &custody.stored {
            ensure!(
                height == HEIGHT && sizes.insert(hash, bytes).is_none(),
                "unexpected preexisting file"
            );
        }
        let originals = sizes.keys().copied().collect();
        let mut ledger = BodyLedger::new(custody);
        ledger.size_for(u64::from(self.config.params.max_block_bytes));
        let display = files
            .body_path(HEIGHT, &self.genesis_hash)
            .parent()
            .ok_or_else(|| eyre!("missing height directory"))?
            .to_owned();
        let directory = OwnerDirectory::open(files.dir())?.ensure_child(
            display
                .file_name()
                .ok_or_else(|| eyre!("missing height name"))?,
        )?;
        Ok(Peer {
            key,
            signer,
            budget,
            record,
            original_record: record_bytes.clone(),
            record_bytes,
            records,
            source: self.clone(),
            root: bodies_dir.to_owned(),
            directory,
            display,
            ledger,
            originals,
            sizes,
        })
    }
}

impl Peer {
    /// Number of distinct original files and successfully published bodies.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    /// Whether this device has any body records.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    /// Apply one unmodified Core PersistSafety action to the simulated device.
    /// The caller must not run a daemon on this installation until finish succeeds.
    ///
    /// # Errors
    /// Rejects a foreign record, height change outside the prefix, or encoding error.
    pub fn persist(&mut self, record: &SafetyRecord) -> Result<()> {
        ensure!(
            record.instance == self.source.instance
                && record.key == self.key
                && record.epoch == self.source.config.epoch.id
                && record.height == HEIGHT
                && record.parent_commit_qc.is_none(),
            "foreign or out-of-prefix record"
        );
        self.record_bytes = record.encode(&*self.source.crypto)?;
        self.record = record.clone();
        Ok(())
    }

    fn check_body(&self, hash: Hash32, body: &AvailableBody) -> Result<()> {
        let header = body.header();
        let source = &self.source;
        let config = &source.config;
        let topology = &source.topology;
        ensure!(
            body.admitted_to(&self.budget)
                && body.source().instance() == source.instance
                && body.source().height() == HEIGHT
                && body.source().block_hash() == hash
                && body.source().config() == config
                && header.instance == source.instance
                && header.height == HEIGHT
                && header.epoch == config.epoch.id
                && header.parent_hash == source.genesis_hash
                && header.parent_result == source.genesis_result
                && header.payload_len <= config.params.max_block_bytes
                && header.proposer == topology.leader(header.origin_view)
                && header.skipped_leaders
                    == topology.skipped_leader_keys(&config.committee, header.origin_view),
            "invalid height-two body at view {}",
            header.origin_view
        );
        Ok(())
    }

    /// Publish a Core-owned body using the production canonical encoder and no-clobber
    /// publisher. Under the stopped-daemon single-writer assumption the ledger replaces
    /// a quadratic rescan on every insertion. The final reopen checks the entire image.
    ///
    /// # Errors
    /// Rejects foreign authority or funding, admission refusal, conflicting bytes or I/O errors.
    pub fn put(&mut self, body: &AvailableBody) -> Result<()> {
        let hash = body.hash(&*self.source.crypto);
        self.check_body(hash, body)?;
        let mut prepared = PreparedBodyWrite::new(body.clone());
        let bytes = prepared.prepare(&self.budget)?;
        let len = u64::try_from(bytes.len())?;
        let name = hex::encode(hash.0);
        if self.sizes.contains_key(&hash) {
            ensure!(
                durable_artifact::check_exact_in(&self.directory, &name, bytes)?,
                "previously durable body disappeared"
            );
            return Ok(());
        }
        ensure!(
            self.ledger.admits(CustodyClass::Proposal, true, len, 0),
            "ordinary admission refused after {} bodies",
            self.len()
        );
        iroha_fs::durable_commit(
            || {
                durable_artifact::publish_in(
                    &NoFaults,
                    &self.directory,
                    &self.display,
                    &name,
                    bytes,
                    || self.directory.revalidate(),
                )
            },
            |error| error,
        )?;
        self.ledger.store(HEIGHT, hash, len);
        self.sizes.insert(hash, len);
        Ok(())
    }

    fn restore(&self, files: &FileBodyStore, hash: Hash32) -> Result<()> {
        let source = AvailabilitySource::new(
            self.source.instance,
            HEIGHT,
            hash,
            self.source.config.clone(),
        )
        .map_err(|error| eyre!("invalid source: {error:?}"))?;
        let mut read = files
            .begin_read(source)
            .map_err(|error| eyre!("open body: {error:?}"))?;
        let BodyReadPoll::Ready(job) = read
            .poll(&self.budget)
            .map_err(|error| eyre!("read body: {error:?}"))?
        else {
            eyre::bail!("stored body {hash:?} unavailable")
        };
        let restored = job
            .complete(&self.budget, &*self.source.crypto)
            .map_err(|(_, error)| eyre!("restore body {hash:?}: {error:?}"))?;
        ensure!(
            restored.hash(&*self.source.crypto) == hash,
            "wrong restored body identity"
        );
        self.check_body(hash, &restored)
    }

    fn validate_record(&self) -> Result<Option<u64>> {
        let record = SafetyRecord::decode(&*self.source.crypto, &self.record_bytes)?;
        ensure!(
            record == self.record
                && record.instance == self.source.instance
                && record.key == self.key
                && record.height == HEIGHT
                && record.epoch == self.source.config.epoch.id
                && record.parent_commit_qc.is_none(),
            "invalid simulated record at handoff"
        );
        let verifier = Verifier::new(
            &*self.source.crypto,
            &self.source.instance,
            &self.source.config.epoch.id,
            &self.source.config.committee,
        );
        for qc in record
            .lock
            .iter()
            .chain(record.timeout.iter().filter_map(|t| t.high_pqc.as_ref()))
        {
            ensure!(
                qc.height == HEIGHT && verifier.verify_qc(qc).is_ok(),
                "invalid retained QC"
            );
        }
        for tc in record
            .high_tc
            .iter()
            .chain(record.alternate_tc.as_deref())
            .chain(
                record
                    .proposal
                    .iter()
                    .flat_map(|p| p.justify.iter().chain(p.exclusion.as_deref())),
            )
        {
            ensure!(
                tc.height == HEIGHT && verifier.verify_tc(tc).is_ok(),
                "invalid retained timeout certificate"
            );
        }
        let mut ceiling = None;
        for (view, hash) in record
            .proposal
            .iter()
            .map(|p| (p.view, p.block_hash))
            .chain(record.prepare.iter().map(|v| (v.view, v.block_hash)))
        {
            ensure!(self.sizes.contains_key(&hash), "missing reserved body");
            ceiling = ceiling.max(Some(view));
        }
        Ok(ceiling)
    }

    /// Complete the stopped-daemon handoff. Verify every signed RS16 record, rebuild the
    /// ordinary production admission ledger from disk, and write and reopen the exact last
    /// simulated record only after the body image passes.
    ///
    /// # Errors
    /// Any failed reauthentication, unexpected file, missing pressure, changed daemon record,
    /// loss of the certified byte or entry reserve, or storage error aborts the handoff.
    pub fn finish(self) -> Result<Inventory> {
        let signing_ceiling = self.validate_record()?;
        ensure!(
            self.len() == FRESH_SLOTS,
            "expected {FRESH_SLOTS} bodies, got {}",
            self.len()
        );
        let files = self.source.files(&self.root, &self.budget)?;
        let custody = files.custody()?;
        ensure!(
            custody.stored.len() == self.len()
                && custody.stored.iter().all(|&(height, hash, len)| {
                    height == HEIGHT && self.sizes.get(&hash) == Some(&len)
                }),
            "reopened file inventory differs from the simulated ledger"
        );
        // The native inventory is sorted by height and hash. Include both endpoints so the
        // observer can see progress without reopening or locking the live daemon's store.
        let probes = (0..8)
            .map(|i| {
                let (_, hash, _) = custody.stored[i * (custody.stored.len() - 1) / 7];
                files.body_path(HEIGHT, &hash)
            })
            .collect();
        let mut ledger = BodyLedger::new(custody);
        let max = u64::from(self.source.config.params.max_block_bytes);
        ledger.size_for(max);
        let bytes = ledger.total();
        ensure!(
            bytes == self.ledger.total()
                && bytes == files.bytes()?
                && bytes + (RESERVE_RECORDS + 1) * record_bound(max) < ledger.cap()
                && !ledger.admits(CustodyClass::Proposal, true, 1, 0)
                && ledger.admits(CustodyClass::Certified, true, record_bound(max), 0),
            "store lacks pure entry pressure or certified capacity"
        );
        let hashes: BTreeSet<_> = self.sizes.keys().copied().collect();
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()?
            .install(|| {
                hashes
                    .par_iter()
                    .try_for_each(|&hash| self.restore(&files, hash))
            })?;
        let instance = &self.source.instance;
        ensure!(
            self.records.load(instance, &self.key)? == RecordState::Present(self.original_record),
            "the offline daemon's record changed during preconditioning"
        );
        self.records
            .write(instance, &self.key, &self.record_bytes)?;
        let (_, record, reopened) = self.source.open_records(
            self.records.records_dir(),
            self.records.log_path(),
            &self.key,
        )?;
        ensure!(
            reopened == self.record_bytes && record == self.record,
            "persisted record changed on reopen"
        );
        Ok(Inventory {
            height: HEIGHT,
            hashes,
            originals: self.originals,
            probes,
            bytes,
            signing_ceiling,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::{
            crypto::core_key,
            payload, records,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use iroha_crypto::Algorithm;
    use iroha_sumeragi::{message::BlockHeader, preimage::payload_hash};

    #[test]
    fn f40_reopens_native_genesis_and_refuses_incomplete_handoff() -> Result<()> {
        let mut config = TestChainConfig::new(World::new(), 1_000);
        let keys: Vec<_> = (0..4)
            .map(|_| KeyPair::random_with_algorithm(Algorithm::BlsNormal))
            .collect();
        config.validator_keys = Some(keys.clone());
        let label = config.chain_id.to_string();
        let chain = CertifiedTestChain::start(config).unwrap();
        let genesis = chain.committed(GENESIS_HEIGHT);
        let source = Source::from_genesis(genesis.block(), &label)?;
        assert_eq!(source.instance, chain.instance());
        assert_eq!(source.genesis_result, chain.tip.2);
        assert_eq!(source.config, chain.scheduled_height_config(HEIGHT));
        let bare = genesis.block().canonical_resultless_proposal().unwrap();
        assert!(Source::from_genesis(&bare, &label).is_err());

        let proposer = source.topology.leader(0);
        let leader = source.config.committee.get(proposer).unwrap();
        let key_pair = keys
            .iter()
            .find(|key| &core_key(key.public_key()).unwrap() == leader)
            .unwrap();
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let directory = root.join("records");
        let log = root.join("install.log");
        let records = FileRecordStore::open(&directory, &log)?;
        assert!(source.open_peer(&directory, &log, root, key_pair).is_err());
        records::register_generated_key(&records, leader)?;
        records::install(
            &records,
            &*source.crypto,
            &source.instance,
            source.config.epoch.id,
            &[(leader.clone(), false)],
            GENESIS_HEIGHT,
            None,
        )?;
        let mut peer = source.open_peer(&directory, &log, root, key_pair)?;
        let original = source.read_record(&directory, &log, key_pair)?;
        assert_eq!(peer.record, original);
        assert!(peer.is_empty());
        assert!(peer.persist(&original).is_err());

        let bytes = payload::encode(&chain.proposal(Some(2_000), Vec::new())).unwrap();
        let header = BlockHeader {
            height: HEIGHT,
            instance: source.instance,
            epoch: source.config.epoch.id,
            origin_view: 0,
            parent_hash: source.genesis_hash,
            parent_result: source.genesis_result,
            payload_hash: payload_hash(&*source.boxed_crypto(), &bytes),
            payload_len: u32::try_from(bytes.len())?,
            availability_digest: Hash32::ZERO,
            proposer,
            skipped_leaders: Vec::new(),
            control_witness: Default::default(),
        };
        let body = chain.author_payload(header, bytes);
        assert!(peer.put(&body).is_err(), "foreign allocation owner");
        peer.budget = chain.execution_budget();
        peer.put(&body)?;
        peer.put(&body)?;
        assert_eq!(peer.len(), 1);
        let hash = body.hash(&*source.crypto);
        peer.restore(&source.files(root, &peer.budget)?, hash)?;
        assert_eq!(source.stored(root)?, [(HEIGHT, hash, peer.ledger.total())]);
        assert!(peer.finish().is_err());
        assert_eq!(source.read_record(&directory, &log, key_pair)?, original);
        Ok(())
    }
}
