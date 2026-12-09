//! Per-event round-driver traces of stock `Core`s: the reference of the Makoto round-driver
//! differential test.
//!
//! Runs the simulator scenarios below with every honest replica of instance 0 behind a recording
//! host that wraps the unmodified fake driver, and every configured signer behind a recording
//! signer. Each honest replica gets one file `<out-dir>/<scenario>-<seed>-<machine>.trace`.
//!
//! Scenarios (`<scenario>` names; the letter selects them on the command line):
//! - `A-view0-crash`, n = 4: the view-0 leader of height 3 is crashed from the start, so height 3
//!   is decided in view 1.
//! - `B-view3`, n = 7: the network drops every proposal of rounds (3, 0), (3, 1) and (3, 2), so
//!   the leaders of those views are silent in turn and height 3 is decided in view 3.
//! - `C-lock-carried`, n = 4: every Commit vote is dropped in [3 s, 9 s)
//!   (`NetRule::DropCommitVotes`). A `PrepareQC` locks the block of the height in progress, the
//!   views time out with timeouts that carry the lock, and every next leader re-proposes the
//!   locked block under the TC.
//! - `D-bad-justify`, n = 7, demotion window 1: the view-0 leader of height 1 is crashed and the
//!   view-1 leader is Byzantine. Its proposals at views ≥ 1 reach the honest replicas re-signed
//!   with its key with a defective justification: at height 1 none (even machines) or the TC
//!   with a forged aggregate signature (odd machines), at height 8 a genuine TC of height 1. No
//!   simulator strategy forges a justification, so this example rewrites them at the honest
//!   ingress; the fake signature scheme lets anyone compute the leader's signature, and with
//!   `--bls` the adversary signs with the Byzantine leader's own secret key.
//! - `E-old-tc`, n = 4: the proposals of (2, 0) and (2, 1) are dropped. A replica that holds
//!   TC(2, 1) is replayed TC(2, 0) and TC(2, 1), and at height 3 both again.
//! - `F-crash-in-view-change`, n = 4: the proposals of (2, 0) and (4, 0) are dropped. At height 2
//!   the first replica whose timeout record is durable while it holds no TC of its view crashes;
//!   at height 4 the first replica that entered view 1 by TC(4, 0), whose records are all durable
//!   (the last with its view-0 timeout; the TC itself is written only with the next signature)
//!   and that signed nothing at (4, 1) yet crashes. Neither leads the next view. Each restarts
//!   300 ms later.
//! - `G-happy`, n = 4: no faults.
//! - `H-store-tail-loss`, n = 4: a replica restarts with its record of height 3 above a block
//!   store that lost its last block, another with its locked record of height 6 likewise (R5),
//!   a third with its locked record of height 9 one above an intact store (R4).
//! - `I-store-behind-record`, n = 4: a replica restarts with its record of height 6 above a
//!   store that lost two blocks (R6), and catches up by block sync.
//! - `J-record-tampered`, n = 4: one restart as in `H` whose record has one retained
//!   certificate or signature altered (by seed: the parent CommitQC under R5, the lock under R5,
//!   the lock under R4, the Prepare signature under R5); the replica halts.
//!
//! The example's network adversary (drops, rewrites, replays) acts at the honest replicas' ingress
//! and only before the scenario's heal time. Dropped messages do not appear in the traces.
//!
//! Line format: space-separated tokens, lowercase hex, `-` for none. Times are the replica's
//! local clock (the simulator's 1 000 000 ms base plus the global time). Header lines:
//! - `T <scenario> <seed> <n> <f> <q> <seat> <machine>`.
//! - `I <instance> <genesis height> <demotion window>`.
//! - `Y bls`, with `--bls` only: the world ran with production cryptography (below).
//! - `K <seat> <key> <key48>`: every seat's key, and the 48-byte key `key ‖ SHA-256(key)[..16]`
//!   that replaces it in the `record48` encodings. With `--bls`:
//!   `K <seat> <key> <key> <proof of possession>`, the 48-byte BLS-normal key twice (the
//!   `record48` encodings are then the records themselves) and its 96-byte Iroha
//!   proof of possession (`iroha_crypto::bls_normal_pop_prove`), which admits it.
//! - `P <from height> <name>=<value> …`: the chain and local parameters that drive the
//!   pacemaker, the derived `t_req` and `t_max_eff`, and the pacemaker constants.
//! - `H <height> <epoch> <epoch context>` for every height the replica entered.
//! - `L <height> <view> <seat>`: `Topology::leader` of every round of a height the replica
//!   entered, up to its last view there + 2 (configuration and applied headers of the replica).
//!
//! Then, per `Core::new` (`S`) and per `Core::handle` (`E`), in order, the event line followed by
//! one `A` line per returned action, in order, one `W` line, one `G` line per signature produced
//! during the call, in order, and one `Z` line:
//! - `S <now> <tip height> <tip block> <tip result> <nonce> <record> <sha256> <record48>`: a
//!   (re)start with the record file found for the signing key (`- - -` if absent).
//! - `X <now>`: a crash (`now`: the controller's crash time, else the last event's time).
//! - `E <now> <event>`. Events: `tick`; `msg <sender seat> <verdict> <note> <frame>` with the
//!   exact Norito frame, the verdict on the certificates it carries (`ok`, `bad`, `?` when the
//!   committee of a certificate's height is not known to the replica, `-` for none; QCs, TCs, a
//!   timeout's `PrepareQC`, a proposal's `justify` and `parent_qc`, a `Status`'s certificates
//!   and sync entries' `CommitQC`s), and the adversary's note (`-`, `replay`,
//!   `byz-missing-justify`, `byz-forged-tc`, `byz-wrong-height-tc`);
//!   `exec <block> <req> valid <result>|invalid|failed|cancelled`;
//!   `applied <height> <block> continuation|boundary`; `built <req> <payload bytes>|-`;
//!   `authored <req> <height> <block>`; `body <height> <block>`; `ready <req>`;
//!   `witness <req> <height> <view>`; `appcontrol <height>`; `recovered <req> 0|1`;
//!   `signfailed <kind> <height> <view>`; `manifestrejected <height> <block>`;
//!   `recovery <height>`; `diverged <height> <block> <local result>`.
//! - `A <action>`: `persist <record> <sha256> <record48>` (the `SafetyRecord::encode` bytes the
//!   driver writes, their SHA-256, and the same record with the 48-byte key);
//!   `send <seat> <frame>`; `bcast <seat,…> <frame>`; `commit <height> <view> <block> <result>`
//!   (of the `CommitQC`); `execute <height> <block> <req> <certified>`;
//!   `discard <height> <block,…>`; `build <req> <height> <view> <max bytes> <exec budget>`;
//!   `author <req> <height> <origin view> <payload bytes>`; `store <height> <block>`;
//!   `acquire|fetch <height> <block> [<seat,…>]`; `disseminate <height> <block> <seat,…>`;
//!   `chunk <seat> <height> <index>`; `servepayload <seat> <height> <block>`;
//!   `serveblocks <seat> <from height> <count> <bytes>`; `rejected <height> <view> <block>`;
//!   `evidence <kind> <height> <view> …`; `witness <req> <height> <view>`;
//!   `drivecontrol <height>`; `control <seat>`; `recoverproposal <req> <height> <block>`;
//!   `fault <debug>`; `halt <debug>`. Seats not in the committee are `x`.
//! - `W <next wakeup>`: `Core::next_wakeup()` after the call (`-`: none).
//! - `G <kind> <preimage> <signature>`: a signature of the replica's signers.
//! - `Z <height> <view> <lock> <high tc view> <timeout view> <awaiting>`: the core's safety state
//!   after the call; the lock is `<view>:<block>:<result>`; the timeout view is that of the last
//!   record written or restored at the current height. `Z -` while crashed.
//!
//! `--bls` (anywhere on the command line) runs the same scenarios with production cryptography
//! instead of the simulator's fake scheme ([`bls`]): every key of the world is a BLS-normal key
//! derived from the world's key seed, every signature is a consensus-suite signature, every
//! aggregate and verification is the consensus suite's, and the chain hash is the Iroha hash,
//! exactly as the production node signs, aggregates, verifies and hashes. The record checksums,
//! block hashes, leader permutations and frames of such traces are therefore production bytes.
//!
//! Usage: `makoto_round_driver_traces [--bls] <out-dir> [seeds] [first-seed] [scenario letters]`.

mod bls {
    //! Production consensus cryptography for the simulated world.
    //!
    //! [`BlsScheme`] mirrors `iroha_core::sumeragi::crypto` (`BlsCrypto`, `KeyPairSigner`,
    //! `core_key`) call for call over the same `iroha_crypto` functions; `iroha_core` itself is
    //! not a dependency of this crate. The correspondence:
    //! - `hash_chunks`: `iroha_crypto::Hash::new_from_chunks` (`BlsCrypto::hash_chunks`).
    //! - `verify`: an admitted key through `bls::consensus::verify` over
    //!   `ConsensusDigest::from_preimage`, any other through `bls::consensus::verify_public_key`
    //!   (`BlsCrypto::verify`, `verify_individual`).
    //! - `aggregate`: `bls::consensus::aggregate`, a refusal as `AggregationError::Refused`
    //!   (`aggregate_signatures`).
    //! - `verify_aggregate`, `verify_aggregate_multi`: fail closed unless every key is admitted
    //!   (and every group's preimage is allowlisted), then
    //!   `bls::consensus::verify_fast_aggregate_iter` and `verify_aggregate_multi_iter`: the path
    //!   of a `BlsCrypto::new()` node crypto, which holds no request-funded aggregate scratch
    //!   (`AggregateInput::prepare`, `AggregateGroups::prepare`).
    //! - Keys: the raw 48-byte payload of a BLS-normal `KeyPair::from_seed` key (`core_key`),
    //!   admitted once with its proof of possession through
    //!   `BlsNormalPopVerifiedKey::from_owned_uncached` (`BlsCrypto::admit`). The production
    //!   height schedule admits every committee key before its configuration reaches a core;
    //!   here every key is admitted when the world derives it.
    //! - Signing: `bls::consensus::sign_preimage`, a refusal as `SigningError::Refused`
    //!   (`KeyPairSigner::sign`).
    //!
    //! The node's crypto is shared by its cores behind an `RwLock`; the simulated world is single
    //! threaded, so a `RefCell` holds the admitted keys here. Nothing else differs.

    use std::{cell::RefCell, collections::BTreeMap};

    use iroha_crypto::{
        Algorithm, BlsNormalPopVerifiedKey, Hash, KeyPair, PrivateKey, bls::consensus,
        bls::consensus::ConsensusDigest, bls_normal_pop_prove,
    };
    use iroha_sumeragi::{
        crypto::{AggregationError, Crypto, SigningError},
        sim::crypto::Scheme,
        types::{AggregateSignature, Hash32, PublicKey, Signature},
    };

    /// One derived key: its secret key, proof of possession and admitted credential.
    struct Entry {
        private: PrivateKey,
        pop: Vec<u8>,
        admitted: BlsNormalPopVerifiedKey,
    }

    /// Production BLS-normal consensus cryptography with every key the world derived.
    #[derive(Default)]
    pub struct BlsScheme {
        keys: RefCell<BTreeMap<PublicKey, Entry>>,
    }

    impl BlsScheme {
        /// The proof of possession of a derived key.
        pub fn pop(&self, key: &PublicKey) -> Option<Vec<u8>> {
            self.keys.borrow().get(key).map(|entry| entry.pop.clone())
        }
    }

    impl Crypto for BlsScheme {
        fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
            Hash32(Hash::new_from_chunks(chunks).into())
        }

        fn verify(&self, pk: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
            let keys = self.keys.borrow();
            match keys.get(pk) {
                Some(entry) => ConsensusDigest::from_preimage(msg)
                    .is_some_and(|digest| consensus::verify(&entry.admitted, &digest, &sig.0)),
                None => {
                    let Some(digest) = ConsensusDigest::from_preimage(msg) else {
                        return false;
                    };
                    let Ok(key) = <&[u8; 48]>::try_from(pk.as_bytes()) else {
                        return false;
                    };
                    consensus::verify_public_key(key, &digest, &sig.0)
                }
            }
        }

        fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
            consensus::aggregate(sigs.iter().map(|sig| &sig.0))
                .map(AggregateSignature)
                .map_err(|_| AggregationError::Refused)
        }

        fn verify_aggregate(
            &self,
            pks: &[&PublicKey],
            msg: &[u8],
            agg: &AggregateSignature,
        ) -> bool {
            let Some(digest) = ConsensusDigest::from_preimage(msg) else {
                return false;
            };
            let keys = self.keys.borrow();
            let lookup = |key: &PublicKey| keys.get(key).map(|entry| &entry.admitted);
            if pks.iter().any(|key| lookup(key).is_none()) {
                return false;
            }
            consensus::verify_fast_aggregate_iter(
                pks.iter().filter_map(|key| lookup(key)),
                &digest,
                &agg.0,
            )
        }

        fn verify_aggregate_multi(
            &self,
            groups: &[(Vec<&PublicKey>, Vec<u8>)],
            agg: &AggregateSignature,
        ) -> bool {
            let keys = self.keys.borrow();
            let lookup = |key: &PublicKey| keys.get(key).map(|entry| &entry.admitted);
            if groups.iter().any(|(keys, message)| {
                ConsensusDigest::from_preimage(message).is_none()
                    || keys.iter().any(|key| lookup(key).is_none())
            }) {
                return false;
            }
            consensus::verify_aggregate_multi_iter(
                groups.iter().filter_map(|(keys, message)| {
                    ConsensusDigest::from_preimage(message)
                        .map(|digest| (keys.iter().filter_map(move |key| lookup(key)), digest))
                }),
                &agg.0,
            )
        }
    }

    impl Scheme for BlsScheme {
        fn derive(&self, seed: &[u8; 32]) -> PublicKey {
            let pair = KeyPair::from_seed(seed.to_vec(), Algorithm::BlsNormal);
            let (algorithm, payload) = pair
                .public_key()
                .try_to_bytes()
                .expect("a derived key encodes");
            assert_eq!(algorithm, Algorithm::BlsNormal, "a BLS-normal key");
            let key = PublicKey::new(payload.to_vec()).expect("a 48-byte consensus key");
            let mut keys = self.keys.borrow_mut();
            if !keys.contains_key(&key) {
                let pop = bls_normal_pop_prove(pair.private_key()).expect("a BLS-normal PoP");
                let admitted =
                    BlsNormalPopVerifiedKey::from_owned_uncached(pair.public_key().clone(), &pop)
                        .unwrap_or_else(|_| panic!("the proof of possession admits its key"));
                keys.insert(
                    key.clone(),
                    Entry {
                        private: pair.private_key().clone(),
                        pop,
                        admitted,
                    },
                );
            }
            key
        }

        fn sign(&self, key: &PublicKey, preimage: &[u8]) -> Result<Signature, SigningError> {
            let keys = self.keys.borrow();
            let entry = keys.get(key).ok_or(SigningError::Refused)?;
            consensus::sign_preimage(&entry.private, preimage)
                .map(Signature)
                .map_err(|_| SigningError::Refused)
        }
    }
}

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write as _,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use iroha_sumeragi::{
    Core,
    api::{Action, Event, ExecOutcome, LocalParams},
    crypto::{Signer, SigningError, Verifier},
    message::{BlockHeader, Evidence, Qc, TimeoutCert, TrafficClass, VoteKind, WireMessage},
    pacemaker,
    preimage::KIND_ECHO,
    safety::{RecordState, SafetyRecord, read_record},
    sim::{
        self, Scenario,
        byz::NetRule,
        crypto::{SimCrypto, kind_name, parse_preimage},
        host::{Backlog, Done, Host, Op, Start, fake_host},
        scenario::Fault,
        world::{World, preview},
    },
    testing::fake_sig,
    topology::Topology,
    types::{
        AppliedConfig, ChainParams, Hash32, HeightConfig, Millis, PublicKey, Signature,
        ValidatorIndex,
    },
};
use sha2::{Digest, Sha256};

/// The example's network adversary at the honest replicas' ingress.
#[derive(Clone, Debug, Default)]
struct Adversary {
    /// Inactive from this local time on (the scenario's heal time).
    until: Millis,
    /// Rounds `(height, view)` whose proposals are dropped.
    drop: Vec<(u64, u64)>,
    /// Seat of a Byzantine leader whose proposals at views ≥ 1 get a defective justification.
    byz_seat: Option<ValidatorIndex>,
    /// Heights whose TCs are replayed to replicas that hold a TC at least as high.
    replay: Vec<u64>,
}

/// Everything recorded about one honest replica.
#[derive(Default)]
struct Recorder {
    machine: usize,
    adversary: Adversary,
    lines: Vec<String>,
    crypto: SimCrypto,
    instance: Hash32,
    genesis: u64,
    window: u64,
    key: Option<PublicKey>,
    local: LocalParams,
    configs: BTreeMap<u64, HeightConfig>,
    seats: BTreeMap<PublicKey, ValidatorIndex>,
    headers: BTreeMap<u64, BlockHeader>,
    /// The last record written or restored.
    record: Option<SafetyRecord>,
    /// Highest view entered per height.
    reached: BTreeMap<u64, u64>,
    /// Leader seats reported by `CoreStatus::leader`, to cross-check the `L` lines.
    observed: BTreeMap<(u64, u64), ValidatorIndex>,
    now: Millis,
    /// TCs held by the core, by `(height, view)`.
    tcs: BTreeMap<(u64, u64), TimeoutCert>,
    /// Replays done: `(TC height, TC view, at height)`.
    replayed: BTreeSet<(u64, u64, u64)>,
    /// Heights at which the Byzantine leader's proposals were rewritten.
    byz_heights: BTreeSet<u64>,
    /// Frames injected or rewritten by the adversary, with their note.
    notes: Vec<(Vec<u8>, &'static str)>,
    dropped: u64,
    rewritten: u64,
    replays: u64,
    events: u64,
    records: u64,
    commits: BTreeMap<u64, u64>,
}

/// Recorders of the current run, pending signatures and the crash controller's clock.
#[derive(Default)]
struct Sink {
    recorders: BTreeMap<usize, Rc<RefCell<Recorder>>>,
    signed: BTreeMap<usize, Vec<String>>,
    /// Highest `(height, view)` of a round message each machine signed.
    last_signed: BTreeMap<usize, (u64, u64)>,
    crash_clock: Option<Millis>,
    /// The record a `Tamper` crash left on each machine, for the replay's copy of a record
    /// that Rust's `read_record` refuses at the restart.
    tampered: BTreeMap<usize, SafetyRecord>,
}

thread_local! {
    static SINK: RefCell<Sink> = RefCell::new(Sink::default());
    /// The production cryptography of the world, with `--bls`.
    static BLS: RefCell<Option<Rc<bls::BlsScheme>>> = const { RefCell::new(None) };
}

/// The installed production cryptography, if any.
fn bls_scheme() -> Option<Rc<bls::BlsScheme>> {
    BLS.with(|slot| slot.borrow().clone())
}

/// The signature of `key` over `preimage` in the world's scheme: the fake signature anyone can
/// compute, or a production signature with the key's own secret key.
fn sign_as(key: &PublicKey, preimage: &[u8]) -> Signature {
    match sim::crypto::scheme() {
        Some(scheme) => scheme
            .sign(key, preimage)
            .expect("the adversary holds the key"),
        None => fake_sig(key, preimage),
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn h(hash: &Hash32) -> String {
    hex(hash.as_bytes())
}

fn value(view: u64, block: &Hash32, result: &Hash32) -> String {
    format!("{view}:{}:{}", h(block), h(result))
}

fn opt<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| v.to_string())
}

/// `key ‖ SHA-256(key)[..16]`: the 48-byte stand-in of a 32-byte simulator key; a 48-byte key
/// stands for itself.
fn key48(key: &PublicKey) -> PublicKey {
    if key.as_bytes().len() == 48 {
        return key.clone();
    }
    let mut raw = key.as_bytes().to_vec();
    raw.extend_from_slice(&Sha256::digest(key.as_bytes())[..16]);
    PublicKey::new(raw).expect("48-byte key")
}

fn vote_kind(kind: VoteKind) -> &'static str {
    match kind {
        VoteKind::Prepare => "prepare",
        VoteKind::Commit => "commit",
    }
}

fn evidence(evidence: &Evidence) -> String {
    match evidence {
        Evidence::ProposalEquivocation(a, _) => {
            format!("proposal-equivocation {} {}", a.height, a.view)
        }
        Evidence::VoteEquivocation(a, _) => format!(
            "vote-equivocation {} {} {} {}",
            a.height,
            a.view,
            vote_kind(a.kind),
            a.signer
        ),
        Evidence::TimeoutEquivocation(a, _) => {
            format!("timeout-equivocation {} {} {}", a.height, a.view, a.signer)
        }
        Evidence::InvalidProposal { proposal, defect } => {
            format!(
                "invalid-proposal {} {} {defect:?}",
                proposal.height, proposal.view
            )
        }
        Evidence::ConflictingCertificates(a, b) => {
            format!(
                "conflicting-certificates {} {} {}",
                a.height, a.view, b.view
            )
        }
    }
}

fn params(local: &LocalParams, config: &HeightConfig) -> String {
    let c = &config.params;
    format!(
        "block_time={} payload_retry_interval={} e_max={} a_max={} max_block_bytes={} \
         epoch_length={} t_base={} t_max={} start_cap={} decay_after={} rebroadcast_interval={} \
         status_keepalive={} build_timeout={} fetch_retry={} sync_retry={} t_req={} t_max_eff={} \
         phi={}/{} qc_latency_initial={} t_retx_min={} delta_nominal={} local_delay_nominal={} \
         exec_retry_initial={}",
        c.block_time,
        c.payload_retry_interval,
        c.e_max,
        c.a_max,
        c.max_block_bytes,
        c.epoch_length,
        local.t_base,
        local.t_max,
        local.start_cap,
        local.decay_after,
        local.rebroadcast_interval,
        local.status_keepalive,
        local.build_timeout,
        local.fetch_retry,
        local.sync_retry,
        pacemaker::t_req_nominal(local, c, config.committee.n()),
        pacemaker::effective_t_max(local, config),
        pacemaker::PHI_NUM,
        pacemaker::PHI_DEN,
        pacemaker::QC_LATENCY_INITIAL,
        pacemaker::T_RETX_MIN,
        pacemaker::DELTA_NOMINAL,
        pacemaker::LOCAL_DELAY_NOMINAL,
        pacemaker::EXEC_RETRY_INITIAL,
    )
}

impl Recorder {
    fn new(machine: usize, adversary: Adversary) -> Self {
        Self {
            machine,
            adversary,
            crypto: SimCrypto::new(),
            ..Self::default()
        }
    }

    fn learn_config(&mut self, height: u64, config: &HeightConfig) {
        for (index, key) in config.committee.members().iter().enumerate() {
            if let Ok(seat) = ValidatorIndex::try_from(index) {
                self.seats.entry(key.clone()).or_insert(seat);
            }
        }
        self.configs.insert(height, config.clone());
    }

    fn learn(&mut self, height: u64, config: &AppliedConfig) {
        match config {
            AppliedConfig::Continuation { after_next } => {
                if let Some(c) = after_next.ready() {
                    self.learn_config(height + 2, c);
                }
            }
            AppliedConfig::Boundary { next, after_next } => {
                self.learn_config(height + 1, next);
                self.learn_config(height + 2, after_next);
            }
        }
    }

    fn seat(&self, key: &PublicKey) -> String {
        self.seats
            .get(key)
            .map_or_else(|| "x".to_owned(), ToString::to_string)
    }

    fn seat_list(&self, keys: &[PublicKey]) -> String {
        if keys.is_empty() {
            return "-".to_owned();
        }
        keys.iter()
            .map(|k| self.seat(k))
            .collect::<Vec<_>>()
            .join(",")
    }

    fn own_seat(&self) -> Option<ValidatorIndex> {
        self.key.as_ref().and_then(|k| self.seats.get(k).copied())
    }

    fn topology(&self, height: u64) -> Option<Topology> {
        let config = self.configs.get(&height)?;
        let headers: Vec<BlockHeader> = self.headers.values().cloned().collect();
        Some(Topology::compute(
            &self.crypto,
            &self.instance,
            &config.epoch,
            &config.committee,
            height,
            self.genesis,
            self.window,
            &headers,
        ))
    }

    fn leads(&self, height: u64, view: u64) -> bool {
        self.own_seat().is_some_and(|seat| {
            self.topology(height)
                .is_some_and(|topo| topo.leader(view) == seat)
        })
    }

    fn record_hex(&self, record: &SafetyRecord) -> String {
        let bytes = record.encode(&self.crypto).unwrap_or_default();
        let wide = SafetyRecord {
            key: key48(&record.key),
            ..record.clone()
        };
        let wide = wide.encode(&self.crypto).unwrap_or_default();
        format!(
            "{} {} {}",
            hex(&bytes),
            hex(&Sha256::digest(&bytes)),
            hex(&wide)
        )
    }

    /// Whether the certificates of `msg` verify under the committees of their heights.
    fn verdict(&self, msg: &WireMessage) -> &'static str {
        let check = |height: u64, ok: &dyn Fn(&Verifier<'_>) -> bool| -> &'static str {
            self.configs.get(&height).map_or("?", |config| {
                let verifier = Verifier::new(
                    &self.crypto,
                    &self.instance,
                    &config.epoch.id,
                    &config.committee,
                );
                if ok(&verifier) { "ok" } else { "bad" }
            })
        };
        let qc = |q: &Qc| check(q.height, &|v| v.verify_qc(q).is_ok());
        let tc = |t: &TimeoutCert| check(t.height, &|v| v.verify_tc(t).is_ok());
        let mut verdicts = Vec::new();
        match msg {
            WireMessage::Qc(q) => verdicts.push(qc(q)),
            WireMessage::Tc(t) => verdicts.push(tc(t)),
            WireMessage::Timeout(t) => verdicts.extend(t.high_pqc.as_ref().map(qc)),
            WireMessage::Proposal(p) => {
                verdicts.extend(p.proposal.justify.as_ref().map(tc));
                verdicts.extend(p.proposal.parent_qc.as_ref().map(qc));
            }
            WireMessage::Status(s) => {
                verdicts.extend(s.committed_qc.as_ref().map(qc));
                verdicts.extend(s.high_pqc.as_ref().map(qc));
                verdicts.extend(s.high_tc.as_ref().map(tc));
            }
            WireMessage::SyncResponse(r) => {
                verdicts.extend(r.blocks.iter().map(|e| qc(&e.commit_qc)));
            }
            WireMessage::Vote(_)
            | WireMessage::SyncRequest(_)
            | WireMessage::PayloadRequest(_)
            | WireMessage::PayloadManifest(_)
            | WireMessage::ApplicationControl(_)
            | WireMessage::PayloadChunk(_) => {}
        }
        if verdicts.is_empty() {
            "-"
        } else if verdicts.contains(&"bad") {
            "bad"
        } else if verdicts.contains(&"?") {
            "?"
        } else {
            "ok"
        }
    }

    fn event(&mut self, event: &Event) -> String {
        let crypto = &self.crypto;
        match event {
            Event::Tick => "tick".to_owned(),
            Event::Message { from, msg } => {
                let bytes = msg.encode().unwrap_or_default();
                let note = self
                    .notes
                    .iter()
                    .position(|(b, _)| *b == bytes)
                    .map_or("-", |i| self.notes.remove(i).1);
                format!(
                    "msg {} {} {note} {}",
                    self.seat(from),
                    self.verdict(msg),
                    hex(&bytes)
                )
            }
            Event::PayloadBuilt { req, payload } => format!(
                "built {req} {}",
                opt(payload.as_ref().map(|p| p.payload.as_slice().len()))
            ),
            Event::PayloadAuthored { req, body } => format!(
                "authored {req} {} {}",
                body.header().height,
                h(&body.hash(crypto))
            ),
            Event::ProposalAdmissionRecovered { req, admission } => {
                format!("recovered {req} {}", u8::from(admission.is_some()))
            }
            Event::SigningFailed {
                kind, height, view, ..
            } => format!("signfailed {kind:?} {height} {view}"),
            Event::ControlWitnessBuilt { req, context, .. } => {
                format!("witness {req} {} {}", context.height, context.view)
            }
            Event::ApplicationControlBuilt { message } => {
                format!("appcontrol {}", message.context.height)
            }
            Event::PayloadReady { req } => format!("ready {req}"),
            Event::Executed {
                block_hash,
                req,
                outcome,
            } => {
                let outcome = match outcome {
                    ExecOutcome::Valid { result, .. } => format!("valid {}", h(result)),
                    ExecOutcome::Invalid => "invalid".to_owned(),
                    ExecOutcome::Failed(_) => "failed".to_owned(),
                    ExecOutcome::Cancelled => "cancelled".to_owned(),
                };
                format!("exec {} {req} {outcome}", h(block_hash))
            }
            Event::BodyAvailable { block } => {
                format!("body {} {}", block.header().height, h(&block.hash(crypto)))
            }
            Event::ManifestRejected { manifest } => format!(
                "manifestrejected {} {}",
                manifest.header.height,
                h(&manifest.hash(crypto))
            ),
            Event::BlockApplied {
                height,
                block_hash,
                config,
                ..
            } => format!(
                "applied {height} {} {}",
                h(block_hash),
                match config {
                    AppliedConfig::Continuation { .. } => "continuation",
                    AppliedConfig::Boundary { .. } => "boundary",
                }
            ),
            Event::PublicationRecoveryRequired { height } => format!("recovery {height}"),
            Event::ApplyDiverged {
                height,
                block_hash,
                local_result,
            } => format!("diverged {height} {} {}", h(block_hash), h(local_result)),
        }
    }

    fn wire(msg: &WireMessage) -> String {
        hex(&msg.encode().unwrap_or_default())
    }

    fn action(&mut self, action: &Action) -> String {
        let crypto = &self.crypto;
        match action {
            Action::PersistSafety(record) => {
                let line = format!("persist {}", self.record_hex(record));
                self.record = Some((**record).clone());
                self.records += 1;
                line
            }
            Action::StoreBody { block } => {
                format!("store {} {}", block.header().height, h(&block.hash(crypto)))
            }
            Action::Send { to, msg } => format!("send {} {}", self.seat(to), Self::wire(msg)),
            Action::Broadcast { to, msg } => {
                format!("bcast {} {}", self.seat_list(to), Self::wire(msg))
            }
            Action::BuildControlWitness { req, context } => {
                format!("witness {req} {} {}", context.height, context.view)
            }
            Action::DriveApplicationControl { context } => {
                format!("drivecontrol {}", context.height)
            }
            Action::ReceiveApplicationControl { from, .. } => {
                format!("control {}", self.seat(from))
            }
            Action::BuildPayload {
                req,
                height,
                view,
                max_bytes,
                exec_budget_ms,
            } => format!("build {req} {height} {view} {max_bytes} {exec_budget_ms}"),
            Action::AuthorPayload {
                req,
                header,
                payload,
                ..
            } => format!(
                "author {req} {} {} {}",
                header.height,
                header.origin_view,
                payload.as_slice().len()
            ),
            Action::RecoverProposalAdmission { req, body } => format!(
                "recoverproposal {req} {} {}",
                body.header().height,
                h(&body.hash(crypto))
            ),
            Action::AcquirePayload { source, .. } => {
                format!("acquire {} {}", source.height(), h(&source.block_hash()))
            }
            Action::ReceivePayloadChunk { from, chunk } => {
                format!("chunk {} {} {}", self.seat(from), chunk.height, chunk.index)
            }
            Action::DisseminatePayload { peers, body } => format!(
                "disseminate {} {} {}",
                body.header().height,
                h(&body.hash(crypto)),
                self.seat_list(peers)
            ),
            Action::Execute {
                block,
                req,
                certified,
            } => format!(
                "execute {} {} {req} {}",
                block.header().height,
                h(&block.hash(crypto)),
                u8::from(*certified)
            ),
            Action::DiscardExecution { height, keep } => format!(
                "discard {height} {}",
                if keep.is_empty() {
                    "-".to_owned()
                } else {
                    keep.iter().map(h).collect::<Vec<_>>().join(",")
                }
            ),
            Action::CommitBlock { commit_qc, .. } => {
                self.commits.insert(commit_qc.height, commit_qc.view);
                format!(
                    "commit {} {} {} {}",
                    commit_qc.height,
                    commit_qc.view,
                    h(&commit_qc.block_hash),
                    h(&commit_qc.result)
                )
            }
            Action::FetchPayload { source, peers } => format!(
                "fetch {} {} {}",
                source.height(),
                h(&source.block_hash()),
                self.seat_list(peers)
            ),
            Action::ServePayload {
                to,
                height,
                block_hash,
            } => format!("servepayload {} {height} {}", self.seat(to), h(block_hash)),
            Action::ServeBlocks {
                to,
                from_height,
                max_count,
                max_bytes,
            } => format!(
                "serveblocks {} {from_height} {max_count} {max_bytes}",
                self.seat(to)
            ),
            Action::PayloadRejected {
                height,
                view,
                block_hash,
            } => format!("rejected {height} {view} {}", h(block_hash)),
            Action::ReportEvidence(e) => format!("evidence {}", evidence(e)),
            Action::LocalFault(fault) => format!("fault {}", format!("{fault:?}").replace(' ', "")),
            Action::Halt(reason) => format!("halt {}", format!("{reason:?}").replace(' ', "")),
        }
    }

    fn state(&self, core: Option<&Core>) -> String {
        let Some(core) = core else {
            return "Z -".to_owned();
        };
        let status = core.status();
        let lock = core.lock().map_or_else(
            || "-".to_owned(),
            |q| value(q.view, &q.block_hash, &q.result),
        );
        let timeout = self
            .record
            .as_ref()
            .filter(|r| r.height == status.height)
            .and_then(SafetyRecord::timeout_view);
        format!(
            "Z {} {} {lock} {} {} {}",
            status.height,
            status.view,
            opt(core.highest_tc().map(|tc| tc.view)),
            opt(timeout),
            u8::from(status.awaiting)
        )
    }

    /// The lines after a `Core::new` or `Core::handle` and the bookkeeping of its outcome.
    fn after(&mut self, actions: &[Action], core: Option<&Core>) {
        for action in actions {
            let line = self.action(action);
            self.lines.push(format!("A {line}"));
        }
        let wakeup = core
            .map(Core::next_wakeup)
            .filter(|w| *w != Millis::MAX)
            .map(|w| w.to_string());
        self.lines.push(format!("W {}", opt(wakeup)));
        let signed = SINK.with(|sink| sink.borrow_mut().signed.remove(&self.machine));
        self.lines.extend(signed.unwrap_or_default());
        let state = self.state(core);
        self.lines.push(state);
        let Some(core) = core else {
            return;
        };
        let status = core.status();
        if !status.awaiting {
            let view = self.reached.entry(status.height).or_insert(status.view);
            *view = (*view).max(status.view);
            if let Some(seat) = status.leader.and_then(|k| self.seats.get(&k).copied()) {
                self.observed.insert((status.height, status.view), seat);
            }
        }
        if let Some(tc) = core.highest_tc() {
            self.tcs
                .entry((tc.height, tc.view))
                .or_insert_with(|| tc.clone());
        }
    }

    /// The network adversary on an arriving message: `None` drops it.
    fn ingress(&mut self, from: &PublicKey, msg: WireMessage) -> Option<WireMessage> {
        if self.now >= self.adversary.until {
            return Some(msg);
        }
        let WireMessage::Proposal(carrier) = &msg else {
            return Some(msg);
        };
        let (height, view) = (carrier.proposal.height, carrier.proposal.view);
        if self.adversary.drop.contains(&(height, view)) {
            self.dropped += 1;
            return None;
        }
        let key = self
            .adversary
            .byz_seat
            .filter(|_| view > 0)
            .and_then(|seat| self.configs.get(&height)?.committee.get(seat).cloned())
            .filter(|key| key == from);
        let (Some(key), WireMessage::Proposal(mut carrier)) = (key, msg.clone()) else {
            return Some(msg);
        };
        self.byz_heights.insert(height);
        let first = self.byz_heights.first() == Some(&height);
        let (justify, note) = if first && self.machine % 2 == 0 {
            (None, "byz-missing-justify")
        } else if first {
            let forged = carrier.proposal.justify.clone().map(|mut tc| {
                tc.agg_sig.0[0] ^= 1;
                tc
            });
            (forged, "byz-forged-tc")
        } else {
            match self.tcs.range(..(height, 0)).next_back() {
                Some((_, tc)) => (Some(tc.clone()), "byz-wrong-height-tc"),
                None => (None, "byz-missing-justify"),
            }
        };
        carrier.proposal.justify = justify;
        carrier.proposal.sig = sign_as(&key, &carrier.proposal.signing_preimage(&self.crypto));
        let msg = WireMessage::Proposal(carrier);
        self.rewritten += 1;
        self.notes.push((msg.encode().unwrap_or_default(), note));
        Some(msg)
    }

    /// Old TCs to replay now: of a replayed height `h`, at or below the TC held when that is at
    /// least TC(h, 1), and once more at height `h + 1`.
    fn replays(&mut self, core: Option<&Core>) -> Vec<(PublicKey, WireMessage)> {
        if self.adversary.replay.is_empty() || self.now >= self.adversary.until {
            return Vec::new();
        }
        let Some(core) = core else {
            return Vec::new();
        };
        let status = core.status();
        let at = status.height;
        let held = core
            .highest_tc()
            .filter(|tc| tc.height == at)
            .map(|tc| tc.view);
        let Some(from) = self.configs.get(&at).and_then(|c| {
            c.committee
                .members()
                .iter()
                .find(|k| Some(*k) != self.key.as_ref())
                .cloned()
        }) else {
            return Vec::new();
        };
        let due: Vec<(u64, u64)> = self
            .tcs
            .keys()
            .copied()
            .filter(|(height, view)| {
                self.adversary.replay.contains(height)
                    && !self.replayed.contains(&(*height, *view, at))
                    && (*height + 1 == at
                        || (*height == at && held.is_some_and(|v| v >= 1 && *view <= v)))
            })
            .collect();
        let mut out = Vec::new();
        for (height, view) in due {
            let Some(tc) = self.tcs.get(&(height, view)).cloned() else {
                continue;
            };
            self.replayed.insert((height, view, at));
            self.replays += 1;
            let msg = WireMessage::Tc(Box::new(tc));
            self.notes
                .push((msg.encode().unwrap_or_default(), "replay"));
            out.push((from.clone(), msg));
        }
        out
    }

    /// The header lines.
    fn header(&self, name: &str, seed: u64) -> String {
        let mut out = String::new();
        let first = self
            .reached
            .keys()
            .next()
            .or_else(|| self.configs.keys().next())
            .copied()
            .unwrap_or(1);
        let Some(config) = self
            .configs
            .get(&first)
            .or_else(|| self.configs.values().next())
        else {
            let _ = writeln!(out, "T {name} {seed} - - - - {}", self.machine);
            return out;
        };
        let committee = &config.committee;
        let _ = writeln!(
            out,
            "T {name} {seed} {} {} {} {} {}",
            committee.n(),
            committee.f(),
            committee.q(),
            opt(self.own_seat()),
            self.machine
        );
        let _ = writeln!(
            out,
            "I {} {} {}",
            h(&self.instance),
            self.genesis,
            self.window
        );
        let scheme = bls_scheme();
        if scheme.is_some() {
            let _ = writeln!(out, "Y bls");
        }
        for (seat, key) in committee.members().iter().enumerate() {
            let pop = scheme.as_ref().map_or_else(String::new, |s| {
                format!(
                    " {}",
                    s.pop(key).map_or_else(|| "-".to_owned(), |p| hex(&p))
                )
            });
            let _ = writeln!(
                out,
                "K {seat} {} {}{pop}",
                hex(key.as_bytes()),
                hex(key48(key).as_bytes())
            );
        }
        let mut last: Option<ChainParams> = None;
        for height in self.reached.keys() {
            if let Some(config) = self.configs.get(height)
                && last != Some(config.params)
            {
                last = Some(config.params);
                let _ = writeln!(out, "P {height} {}", params(&self.local, config));
            }
        }
        for height in self.reached.keys() {
            if let Some(config) = self.configs.get(height) {
                let _ = writeln!(
                    out,
                    "H {height} {} {}",
                    config.epoch.id.epoch,
                    h(&config.epoch.id.context)
                );
                if config.committee != *committee {
                    eprintln!(
                        "machine {}: committee of height {height} differs",
                        self.machine
                    );
                }
            }
        }
        for (&height, &view) in &self.reached {
            let Some(topology) = self.topology(height) else {
                continue;
            };
            for v in 0..=view + 2 {
                let _ = writeln!(out, "L {height} {v} {}", topology.leader(v));
            }
        }
        out
    }

    /// Rounds whose observed leader differs from the computed one.
    fn leader_mismatches(&self) -> Vec<(u64, u64)> {
        self.observed
            .iter()
            .filter(|((height, view), seat)| {
                self.topology(*height)
                    .is_some_and(|topology| topology.leader(*view) != **seat)
            })
            .map(|(round, _)| *round)
            .collect()
    }
}

/// A configured signer whose every signature is logged for its machine.
struct RecordingSigner {
    inner: Arc<dyn Signer>,
    machine: usize,
}

impl Signer for RecordingSigner {
    fn public_key(&self) -> &PublicKey {
        self.inner.public_key()
    }

    fn sign(&self, preimage: &[u8]) -> Result<Signature, SigningError> {
        let signature = self.inner.sign(preimage);
        if let Ok(sig) = &signature {
            let slot = parse_preimage(preimage);
            let kind = slot.map_or("other", |s| kind_name(s.kind));
            SINK.with(|sink| {
                let mut sink = sink.borrow_mut();
                sink.signed.entry(self.machine).or_default().push(format!(
                    "G {kind} {} {}",
                    hex(preimage),
                    hex(&sig.0)
                ));
                if let Some(slot) = slot.filter(|s| s.kind != KIND_ECHO) {
                    let last = sink.last_signed.entry(self.machine).or_default();
                    *last = (*last).max((slot.height, slot.view));
                }
            });
        }
        signature
    }
}

/// The unmodified fake driver with a recorder around `Core::new` and `Core::handle`, and the
/// example's network adversary at its ingress.
struct TraceHost {
    inner: Box<dyn Host>,
    machine: usize,
    rec: Rc<RefCell<Recorder>>,
}

fn trace_host(machine: usize, instance: usize) -> Box<dyn Host> {
    let inner = fake_host(machine, instance);
    let rec = (instance == 0)
        .then(|| SINK.with(|sink| sink.borrow().recorders.get(&machine).cloned()))
        .flatten();
    match rec {
        Some(rec) => Box::new(TraceHost {
            inner,
            machine,
            rec,
        }),
        None => inner,
    }
}

impl Host for TraceHost {
    fn start(&mut self, mut start: Start) -> Result<Vec<Action>, Box<dyn std::error::Error>> {
        let now = start.now;
        let machine = self.machine;
        start.signers = std::mem::take(&mut start.signers)
            .into_iter()
            .map(|inner| {
                let signer: Arc<dyn Signer> = Arc::new(RecordingSigner { inner, machine });
                signer
            })
            .collect();
        let key = start.signers.first().map(|s| s.public_key().clone());
        {
            let mut rec = self.rec.borrow_mut();
            let init = &start.init;
            rec.now = now;
            rec.instance = init.instance;
            rec.genesis = init.genesis_height;
            rec.window = init.demotion_window;
            rec.local = start.local;
            rec.key.clone_from(&key);
            for (height, slot) in &init.configs {
                if let Some(config) = slot.ready() {
                    rec.learn_config(*height, config);
                }
            }
            for header in &init.recent_headers {
                rec.headers.insert(header.height, header.clone());
            }
            let found = key.as_ref().and_then(|k| {
                init.records
                    .iter()
                    .find(|(x, _, retired)| x == k && !retired)
                    .map(|(_, state, _)| state)
            });
            let (file, restored) = match (key.as_ref(), found) {
                (Some(k), Some(state @ RecordState::Present(bytes))) => (
                    format!("{} {}", hex(bytes), hex(&Sha256::digest(bytes))),
                    read_record(&rec.crypto, &init.instance, k, state)
                        .ok()
                        .flatten(),
                ),
                _ => ("- -".to_owned(), None),
            };
            // A tampered record Rust refuses (R1) still reaches the replay, which must refuse
            // it too.
            let tampered = SINK.with(|sink| sink.borrow_mut().tampered.remove(&machine));
            let wide = restored.as_ref().or(tampered.as_ref()).map_or_else(
                || "-".to_owned(),
                |r| {
                    let wide = SafetyRecord {
                        key: key48(&r.key),
                        ..r.clone()
                    };
                    hex(&wide.encode(&rec.crypto).unwrap_or_default())
                },
            );
            rec.record = restored;
            let tip = &init.tip;
            let line = format!(
                "S {now} {} {} {} {} {file} {wide}",
                tip.height,
                h(&tip.block_hash),
                h(&tip.result),
                init.nonce
            );
            rec.lines.push(line);
            rec.events += 1;
        }
        let actions = self.inner.start(start)?;
        self.rec.borrow_mut().after(&actions, self.inner.core());
        Ok(actions)
    }

    fn crash(&mut self) {
        let at = SINK.with(|sink| sink.borrow_mut().crash_clock.take());
        {
            let mut rec = self.rec.borrow_mut();
            let at = at.unwrap_or(rec.now);
            rec.lines.push(format!("X {at}"));
        }
        self.inner.crash();
    }

    fn running(&self) -> bool {
        self.inner.running()
    }

    fn receive(&mut self, from: PublicKey, msg: WireMessage, class: TrafficClass) {
        let Some(msg) = self.rec.borrow_mut().ingress(&from, msg) else {
            return;
        };
        self.inner.receive(from, msg, class);
        let replays = self.rec.borrow_mut().replays(self.inner.core());
        for (from, msg) in replays {
            let class = msg.traffic_class();
            self.inner.receive(from, msg, class);
        }
    }

    fn deliver(&mut self, event: Event) {
        self.inner.deliver(event);
    }

    fn has_input(&self) -> bool {
        self.inner.has_input()
    }

    fn next_input(&mut self, now: Millis) -> Option<Event> {
        self.inner.next_input(now)
    }

    fn handle(&mut self, now: Millis, event: Event) -> Vec<Action> {
        {
            let mut rec = self.rec.borrow_mut();
            rec.now = now;
            if let Event::BlockApplied {
                height,
                header,
                config,
                ..
            } = &event
            {
                rec.learn(*height, config);
                rec.headers.insert(header.height, (**header).clone());
            }
            let what = rec.event(&event);
            rec.lines.push(format!("E {now} {what}"));
            rec.events += 1;
        }
        let actions = self.inner.handle(now, event);
        self.rec.borrow_mut().after(&actions, self.inner.core());
        actions
    }

    fn next_wakeup(&self) -> Millis {
        self.inner.next_wakeup()
    }

    fn persisting(&mut self, write: u64) {
        self.inner.persisting(write);
    }

    fn gate(&mut self, effect: Action) -> Option<Action> {
        self.inner.gate(effect)
    }

    fn durable(&mut self, write: u64) -> Vec<Action> {
        self.inner.durable(write)
    }

    fn core(&self) -> Option<&Core> {
        self.inner.core()
    }

    fn held(&self) -> Vec<Action> {
        self.inner.held()
    }

    fn ingress_drops(&self) -> u64 {
        self.inner.ingress_drops()
    }

    fn owns_io(&self) -> bool {
        self.inner.owns_io()
    }

    fn poll(&mut self, now: Millis) -> Vec<Op> {
        self.inner.poll(now)
    }

    fn complete(&mut self, now: Millis, done: Done) {
        self.inner.complete(now, done);
    }

    fn backlog(&self) -> Option<Backlog> {
        self.inner.backlog()
    }
}

/// Where the crash controller crashes a replica inside a view change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// Its timeout record of the current view is durable and it holds no TC of that view.
    AfterTimeout,
    /// It entered view `v ≥ 1` by TC(v − 1) (held in memory only: the core writes `high_tc` with
    /// its next signature), every record it wrote is durable, the last with its timeout of view
    /// `v − 1`, and it has signed nothing at `(h, v)`.
    AfterTc,
    /// Its record of height `h` is durable, its block store ends at `h − 1`, and the crash
    /// then drops the last `k` blocks of that store (Kura tail loss): with `k = 1` the record is
    /// at `tip + 2` and the restart recommits `h − 1` from the record's parent (R5); with
    /// `k ≥ 2` the record is above that and the key abstains below `h` (R6).
    NewHeight(usize, Tamper),
    /// As `NewHeight`, once the record of height `h` also holds the lock of `h` (the replica's
    /// Commit vote is durable).
    Locked(usize, Tamper),
}

/// The alteration of the durable record a `NewHeight` or `Locked` crash makes before the restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tamper {
    None,
    /// One byte of the parent CommitQC's aggregate signature.
    ParentAggregate,
    /// One byte of the lock's aggregate signature.
    LockAggregate,
    /// One byte of the retained Prepare signature.
    PrepareSignature,
}

/// Crashes the first honest replica that reaches the next `(height, moment)` and restarts it
/// `down` ms later (polled every 2 ms by scripted faults).
struct Controller {
    steps: VecDeque<(u64, Moment)>,
    down: Millis,
    restart: Option<(usize, Millis)>,
    log: Vec<String>,
}

fn poll(ctl: &RefCell<Controller>, w: &mut World) {
    let mut ctl = ctl.borrow_mut();
    if let Some((m, at)) = ctl.restart {
        if w.now >= at {
            ctl.restart = None;
            ctl.log.push(format!("restart m{m} at {}", w.now));
            w.restart(m);
        }
        return;
    }
    let Some(&(height, moment)) = ctl.steps.front() else {
        return;
    };
    let mut hit = None;
    for m in 0..w.machines.len() {
        if w.machines[m].byz || !w.machines[m].up {
            continue;
        }
        let Some(r) = w.replica_of(m, 0) else {
            continue;
        };
        let replica = &w.replicas[r];
        let Some(core) = replica.host.core() else {
            continue;
        };
        let status = core.status();
        let view = status.view;
        if status.height != height || status.awaiting {
            continue;
        }
        let durable = replica
            .keys
            .first()
            .and_then(|k| replica.records.get(k))
            .map(|d| &d.record)
            .filter(|record| record.height == height);
        let tc = core.highest_tc().map(|tc| tc.view);
        let next = if moment == Moment::AfterTimeout {
            view + 1
        } else {
            view
        };
        let (leads, signed, written) = SINK.with(|sink| {
            let sink = sink.borrow();
            let rec = sink.recorders.get(&m).map(|rec| rec.borrow());
            (
                rec.as_ref().is_some_and(|rec| rec.leads(height, next)),
                sink.last_signed.get(&m).copied().unwrap_or_default(),
                rec.and_then(|rec| rec.record.clone()),
            )
        });
        let stored = replica.store.last().map(|(_, qc)| qc.height);
        let due = match moment {
            Moment::NewHeight(..) => durable.is_some() && stored == Some(height - 1),
            Moment::Locked(..) => {
                durable.is_some_and(|d| d.lock.is_some()) && stored == Some(height - 1)
            }
            Moment::AfterTimeout => {
                durable
                    .and_then(|d| d.timeout.as_ref())
                    .is_some_and(|t| t.view == view)
                    && tc.is_none_or(|t| t < view)
            }
            Moment::AfterTc => {
                view >= 1
                    && tc == Some(view - 1)
                    && durable
                        .and_then(|d| d.timeout.as_ref())
                        .is_some_and(|t| t.view + 1 == view)
                    && durable == written.as_ref()
                    && signed < (height, view)
            }
        };
        if due && !leads {
            hit = Some((m, view));
            break;
        }
    }
    if let Some((m, view)) = hit {
        ctl.steps.pop_front();
        ctl.restart = Some((m, w.now + ctl.down));
        ctl.log.push(format!(
            "crash m{m} at {} h{height} v{view} {moment:?}",
            w.now
        ));
        let local = w.machines[m].clock.local(w.now);
        SINK.with(|sink| sink.borrow_mut().crash_clock = Some(local));
        w.crash(m);
        let (lost, tamper) = match moment {
            Moment::NewHeight(lost, tamper) | Moment::Locked(lost, tamper) => (lost, tamper),
            _ => (0, Tamper::None),
        };
        if let Some(r) = w.replica_of(m, 0) {
            if lost > 0 {
                let store = &mut w.replicas[r].store;
                store.truncate(store.len().saturating_sub(lost));
                ctl.log
                    .push(format!("truncate m{m} by {lost} to {}", store.len()));
            }
            if tamper != Tamper::None {
                let altered = tamper_record(w, r, tamper);
                ctl.log.push(format!("tamper m{m} {tamper:?} {altered}"));
            }
        }
    }
}

/// Flip one byte of the field `tamper` names in replica `r`'s durable record and re-encode it
/// as the replica would have written it; `false` if the record has no such field.
fn tamper_record(w: &mut World, r: usize, tamper: Tamper) -> bool {
    let Some(key) = w.replicas[r].keys.first().cloned() else {
        return false;
    };
    let Some(durable) = w.replicas[r].records.get(&key) else {
        return false;
    };
    let mut record = durable.record.clone();
    let altered = match tamper {
        Tamper::None => false,
        Tamper::ParentAggregate => record
            .parent_commit_qc
            .as_mut()
            .map(|qc| qc.agg_sig.0[47] ^= 1)
            .is_some(),
        Tamper::LockAggregate => record
            .lock
            .as_mut()
            .map(|qc| qc.agg_sig.0[47] ^= 1)
            .is_some(),
        Tamper::PrepareSignature => record
            .prepare_signature
            .as_mut()
            .map(|sig| sig.0[47] ^= 1)
            .is_some(),
    };
    if altered {
        let bytes = record.encode(&w.hasher).expect("encode a tampered record");
        let m = w.replicas[r].machine;
        SINK.with(|sink| sink.borrow_mut().tampered.insert(m, record.clone()));
        let durable = w.replicas[r].records.get_mut(&key).expect("present above");
        durable.record = record;
        durable.bytes = bytes;
    }
    altered
}

/// One scenario run with its example-level adversary and crash controller.
struct Run {
    letter: char,
    sc: Scenario,
    adversary: Adversary,
    controller: Option<Rc<RefCell<Controller>>>,
}

impl Run {
    fn new(letter: char, sc: Scenario) -> Self {
        Self {
            letter,
            sc,
            adversary: Adversary::default(),
            controller: None,
        }
    }
}

/// `(machine, seat)` of the leader of `(height, view)` (no demotions, as `preview` assumes).
fn leader_of(sc: &Scenario, height: u64, view: u64) -> (usize, ValidatorIndex) {
    let (topology, machine_of) = preview(sc, height);
    let seat = topology.leader(view);
    let machine = usize::try_from(seat)
        .ok()
        .and_then(|i| machine_of.get(i).copied())
        .expect("leader machine");
    (machine, seat)
}

fn scenario_a(seed: u64) -> Run {
    let mut sc = Scenario::base("A-view0-crash", seed, 4);
    let (leader, _) = leader_of(&sc, 3, 0);
    sc.script.push((0, Fault::Crash(leader)));
    sc.duration = 20_000;
    Run::new('A', sc)
}

fn scenario_b(seed: u64) -> Run {
    let mut sc = Scenario::base("B-view3", seed, 7);
    sc.heal_at = 20_000;
    sc.duration = 30_000;
    let mut run = Run::new('B', sc);
    run.adversary.drop = vec![(3, 0), (3, 1), (3, 2)];
    run
}

fn scenario_c(seed: u64) -> Run {
    let mut sc = Scenario::base("C-lock-carried", seed, 4);
    sc.net_rules = vec![NetRule::DropCommitVotes {
        from: 3_000,
        until: 9_000,
    }];
    sc.heal_at = 9_000;
    sc.duration = 25_000;
    Run::new('C', sc)
}

fn scenario_d(seed: u64) -> Run {
    let mut sc = Scenario::base("D-bad-justify", seed, 7);
    sc.demotion_window = 1;
    let (crashed, _) = leader_of(&sc, 1, 0);
    let (byz, seat) = leader_of(&sc, 1, 1);
    sc.script.push((0, Fault::Crash(crashed)));
    sc.byz = vec![(byz, Vec::new())];
    sc.heal_at = 23_000;
    sc.duration = 30_000;
    let mut run = Run::new('D', sc);
    run.adversary.byz_seat = Some(seat);
    run
}

fn scenario_e(seed: u64) -> Run {
    let mut sc = Scenario::base("E-old-tc", seed, 4);
    sc.heal_at = 16_000;
    sc.duration = 26_000;
    let mut run = Run::new('E', sc);
    run.adversary.drop = vec![(2, 0), (2, 1)];
    run.adversary.replay = vec![2];
    run
}

fn scenario_f(seed: u64) -> Run {
    let mut sc = Scenario::base("F-crash-in-view-change", seed, 4);
    sc.heal_at = 22_000;
    sc.duration = 30_000;
    let controller = Rc::new(RefCell::new(Controller {
        steps: VecDeque::from([(2, Moment::AfterTimeout), (4, Moment::AfterTc)]),
        down: 300,
        restart: None,
        log: Vec::new(),
    }));
    let mut t = 500;
    while t < sc.heal_at {
        let ctl = Rc::clone(&controller);
        sc.script
            .push((t, Fault::Custom(Box::new(move |w| poll(&ctl, w)))));
        t += 2;
    }
    let mut run = Run::new('F', sc);
    run.adversary.drop = vec![(2, 0), (4, 0)];
    run.controller = Some(controller);
    run
}

/// `H-store-tail-loss`, n = 4: a replica crashes once its record of height 3 is durable and
/// loses its last block, another once its record of height 6 holds a lock (R5: the restart
/// verifies the record's certificates, recommits the lost height from the record's parent and
/// resumes the record's height); a third crashes once its record of height 9 holds a lock and
/// keeps its store (R4).
fn scenario_h(seed: u64) -> Run {
    tail_loss(
        Scenario::base("H-store-tail-loss", seed, 4),
        'H',
        &[
            (3, Moment::NewHeight(1, Tamper::None)),
            (6, Moment::Locked(1, Tamper::None)),
            (9, Moment::Locked(0, Tamper::None)),
        ],
    )
}

/// `J-record-tampered`, n = 4: one restart of `H` with an altered record, which the replica
/// must refuse (it halts): by `seed % 4`, the parent CommitQC under R5, the lock under R5, the
/// lock under R4, or the retained Prepare signature under R5.
fn scenario_j(seed: u64) -> Run {
    let step = match seed % 4 {
        1 => (3, Moment::NewHeight(1, Tamper::ParentAggregate)),
        2 => (6, Moment::Locked(1, Tamper::LockAggregate)),
        3 => (5, Moment::Locked(0, Tamper::LockAggregate)),
        _ => (4, Moment::Locked(1, Tamper::PrepareSignature)),
    };
    let mut sc = Scenario::base("J-record-tampered", seed, 4);
    // The controller picks the replica at run time; only it halts.
    sc.checks.may_halt = (0..4).collect();
    tail_loss(sc, 'J', &[step])
}

/// `I-store-behind-record`, n = 4: a replica crashes once its record of height 6 is durable
/// and loses its last two blocks (R6: it abstains below height 6 until block sync brings its
/// store back, then resumes height 6 from the record).
fn scenario_i(seed: u64) -> Run {
    tail_loss(
        Scenario::base("I-store-behind-record", seed, 4),
        'I',
        &[(6, Moment::NewHeight(2, Tamper::None))],
    )
}

fn tail_loss(mut sc: Scenario, letter: char, steps: &[(u64, Moment)]) -> Run {
    sc.heal_at = 24_000;
    sc.duration = 40_000;
    let controller = Rc::new(RefCell::new(Controller {
        steps: steps.iter().copied().collect(),
        down: 300,
        restart: None,
        log: Vec::new(),
    }));
    let mut t = 500;
    while t < sc.heal_at {
        let ctl = Rc::clone(&controller);
        sc.script
            .push((t, Fault::Custom(Box::new(move |w| poll(&ctl, w)))));
        t += 2;
    }
    let mut run = Run::new(letter, sc);
    run.controller = Some(controller);
    run
}

fn scenario_g(seed: u64) -> Run {
    let mut sc = Scenario::base("G-happy", seed, 4);
    sc.duration = 15_000;
    Run::new('G', sc)
}

fn runs(seed: u64) -> Vec<Run> {
    vec![
        scenario_a(seed),
        scenario_b(seed),
        scenario_c(seed),
        scenario_d(seed),
        scenario_e(seed),
        scenario_f(seed),
        scenario_g(seed),
        scenario_h(seed),
        scenario_i(seed),
        scenario_j(seed),
    ]
}

fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    let with_bls = all.iter().any(|a| a == "--bls");
    let mut args = all.into_iter().filter(|a| a != "--bls");
    let dir = PathBuf::from(args.next().expect("output directory"));
    let seeds: u64 = args.next().map_or(1, |s| s.parse().expect("seed count"));
    let first: u64 = args.next().map_or(1, |s| s.parse().expect("first seed"));
    let only: String = args.next().unwrap_or_else(|| "ABCDEFGHIJ".to_owned());
    fs::create_dir_all(&dir).expect("create output directory");
    if with_bls {
        // Before any scenario is built: scenarios derive their keys and leaders on creation.
        let scheme = Rc::new(bls::BlsScheme::default());
        BLS.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&scheme)));
        let scheme: Rc<dyn sim::crypto::Scheme> = scheme;
        sim::crypto::install_scheme(Some(scheme));
    }
    for seed in first..first + seeds {
        for run in runs(seed) {
            if !only.contains(run.letter) {
                continue;
            }
            let Run {
                mut sc,
                adversary,
                controller,
                ..
            } = run;
            let honest: Vec<usize> = (0..sc.n).filter(|m| !sc.is_byz(*m)).collect();
            SINK.with(|sink| {
                let mut sink = sink.borrow_mut();
                *sink = Sink::default();
                for &m in &honest {
                    let clock = sc.clocks.get(m).copied().unwrap_or_default();
                    let adversary = Adversary {
                        until: clock.local(sc.heal_at),
                        ..adversary.clone()
                    };
                    let rec = Recorder::new(m, adversary);
                    sink.recorders.insert(m, Rc::new(RefCell::new(rec)));
                }
            });
            sc.host = trace_host;
            let (name, n) = (sc.name.clone(), sc.n);
            let verdict = match sim::run(sc) {
                Ok(_) => "ok".to_owned(),
                Err(report) => {
                    eprintln!("{report}");
                    format!("violation {}", report.lines().nth(2).unwrap_or("").trim())
                }
            };
            let recorders = SINK.with(|sink| std::mem::take(&mut sink.borrow_mut().recorders));
            let (mut events, mut records, mut dropped, mut rewritten, mut replays) =
                (0, 0, 0, 0, 0);
            let mut rounds = BTreeSet::new();
            let mut commits: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
            for (machine, rec) in &recorders {
                let rec = rec.borrow();
                events += rec.events;
                records += rec.records;
                dropped += rec.dropped;
                rewritten += rec.rewritten;
                replays += rec.replays;
                for (&height, &view) in &rec.reached {
                    rounds.extend((1..=view).map(|v| (height, v)));
                }
                for (&height, &view) in &rec.commits {
                    commits.entry(height).or_default().insert(view);
                }
                let mismatches = rec.leader_mismatches();
                if !mismatches.is_empty() {
                    eprintln!("{name} machine {machine}: leader mismatches at {mismatches:?}");
                }
                let mut text = rec.header(&name, seed);
                for line in &rec.lines {
                    text.push_str(line);
                    text.push('\n');
                }
                let path = dir.join(format!("{name}-{seed}-{machine}.trace"));
                fs::write(path, text).expect("write trace");
            }
            let above: Vec<String> = rounds.iter().map(|(h, v)| format!("{h}:{v}")).collect();
            let late: Vec<String> = commits
                .iter()
                .filter(|(_, views)| views.iter().any(|v| *v > 0) || views.len() > 1)
                .map(|(h, views)| {
                    let views: Vec<String> = views.iter().map(ToString::to_string).collect();
                    format!("{h}@{}", views.join("/"))
                })
                .collect();
            println!(
                "{name} seed {seed} n {n}{}: {} traces, {events} events, {records} records, \
                 {} rounds above view 0 [{}], commits above view 0 [{}], top height {}, \
                 dropped {dropped}, rewritten {rewritten}, replayed {replays}, {verdict}",
                if with_bls { " bls" } else { "" },
                recorders.len(),
                rounds.len(),
                above.join(" "),
                late.join(" "),
                opt(commits.keys().next_back()),
            );
            if let Some(controller) = controller {
                for line in &controller.borrow().log {
                    println!("  {line}");
                }
            }
        }
    }
}
