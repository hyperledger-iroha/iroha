//! In-process CPU-time pipeline benchmark: one validator's work per phase on full blocks of
//! independently signed, fee-paying asset transfers.
//!
//! The benchmark drives the real Core path through `CertifiedTestChain`: an original signed
//! genesis with the `20k-transfers` block limits (2,048 network inputs, 100 ms cadence) or
//! `--one-second` (20,000 inputs, 1,000 ms cadence). Both use the
//! paid benchmark's fee policy (one unit of the canonical fee asset, burned), 128 funded payers,
//! and for each block: stateless admission, the production payload assembler, native RS16
//! availability authoring, the native `StateExecutor` thread, commit-certificate preparation,
//! durable Kura append and State publication. The fixture feeds admitted inputs directly to
//! the assembler and signs the three Commit votes with the committee's keys. The signed
//! cadence advances ledger time. It does not pace the host or measure network block times.
//!
//! Each phase reports wall time, calling-thread CPU, process CPU and per-thread CPU (macOS),
//! per block and per transfer, as a human table and as `JSON {...}` lines. Every block is
//! verified after timing (inputs, signatures, paid receipts, readback through canonical
//! history, wire round trip, every balance and the fee supply), so a broken path cannot report
//! a number. See `specs/sumeragi_localnet_throughput.md`, "In-process pipeline benchmark".
//!
//! Build (release; together with `iroha3d` so feature unification matches the node):
//! `cargo build --release -p irohad --bin iroha3d -p integration_tests --example transfer_pipeline_bench`
//! Run: `target/release/examples/transfer_pipeline_bench --help`.

#![allow(
    clippy::cast_precision_loss,
    clippy::too_many_arguments,
    clippy::similar_names,
    clippy::doc_markdown,
    clippy::struct_field_names
)]

use std::{
    collections::{BTreeMap, HashMap},
    fs::{File, OpenOptions},
    io::{BufRead as _, BufReader, Write as _},
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    path::PathBuf,
    process::{Child, Command},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use iroha_core::{
    state::{StateReadOnly as _, World, WorldReadOnly as _},
    sumeragi::{
        payload::{self, Assembly},
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::{Account, AccountAdmissionPolicy, AccountId},
    asset::{
        AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId,
        instructions::TransferAsset,
    },
    block::consensus::NexusFeeSettlementV1,
    domain::Domain,
    isi::{InstructionBox, Mint, Register, Transfer, TransferBox},
    nexus::FeeDebitSource,
    parameter::{Parameter, system::BlockParameters},
    transaction::{
        Executable, FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction,
        TransactionBuilder, TransactionEntrypoint,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::{numeric::Quantity, time::TimeSource};
use iroha_sumeragi::types::{ControlWitness, Hash32};
use norito::json::{Map, Value};

/// Output schema version of the `JSON` lines.
const SCHEMA: u64 = 1;
/// Payers of the qualification workloads (`transfer_throughput.rs`).
const DEFAULT_PAYERS: usize = 128;
/// The input and cadence limits are selected together in the original signed genesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockProfile {
    max_inputs: NonZeroU32,
    cadence_ms: NonZeroU64,
}

const DEFAULT_PROFILE: BlockProfile = BlockProfile {
    max_inputs: BlockParameters::TRANSFER_BENCHMARK_INPUTS,
    cadence_ms: NonZeroU64::new(BlockParameters::THROUGHPUT_BENCHMARK_CADENCE_MS).expect("cadence"),
};
const ONE_SECOND: BlockProfile = BlockProfile {
    max_inputs: BlockParameters::TRANSFER_ONE_SECOND_INPUTS,
    cadence_ms: NonZeroU64::new(BlockParameters::TRANSFER_ONE_SECOND_CADENCE_MS).expect("cadence"),
};
/// Genesis creation time of the fixture chain.
const GENESIS_MS: u64 = 10_000;
/// Principal and fee units minted to every payer at genesis.
const PAYER_FUNDS: u32 = 1_000_000_000;

impl BlockProfile {
    /// Hypothetical serial CPU cost if execution used exactly the per-transfer
    /// budget. The one-second target gives execution 500 ms for 20,000 inputs.
    /// The short profile keeps its existing 50 µs serial projection.
    fn execution_budget_ms(self, inputs: usize) -> f64 {
        let micros = if self == ONE_SECOND { 25.0 } else { 50.0 };
        inputs as f64 * micros / 1e3
    }
}

/// Major faults (page-ins) per block from which a block is flagged as `PAGING`: its CPU times
/// may be inflated by swap-in work.
const MAJOR_FAULT_FLAG: u64 = 100;

/// Smallest frame that a node writes before its certificate.
const EARLY_BODY_BYTES: u64 = 1024 * 1024;

/// Phases in execution order. `qc_probe`, `prepare_repeat`, `async_tail` and `readback` are
/// measurement aids (see the specification section); the others are pipeline work.
/// `publish_ack` is the prefix of `publish` through State acknowledgement, before readback.
const PHASES: [&str; 12] = [
    "qc_probe",
    "admission",
    "assemble",
    "availability",
    "execute",
    "prepare",
    "append",
    "prepare_repeat",
    "publish",
    "async_tail",
    "readback",
    "publish_ack",
];

/// Derived quantities (process CPU and wall, same units as phases).
const DERIVED: [&str; 6] = [
    "prepare_net",
    "publish_worker",
    "V_build_to_certificate",
    "D_post_certificate",
    "block_path",
    "admission_plus_block_path",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Workload {
    Disjoint,
    Shared,
    /// Payers, recipients and amounts that follow no order.
    Mixed,
}

impl Workload {
    fn label(self) -> &'static str {
        match self {
            Self::Disjoint => "disjoint",
            Self::Shared => "shared",
            Self::Mixed => "mixed",
        }
    }

    /// Payer pair, recipient pair and amount of the payment with this serial number.
    fn payment(self, serial: u64, pairs: usize) -> (usize, usize, u64) {
        let count = pairs as u64;
        let index = |value: u64| usize::try_from(value % count).expect("pair index");
        let payer = index(serial);
        match self {
            Self::Disjoint => (payer, payer, 1),
            Self::Shared => (payer, 0, 1),
            Self::Mixed => {
                // SplitMix64 of the serial number: the same payments on every build and run.
                let mut word = serial.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                word = (word ^ (word >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                word = (word ^ (word >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                word ^= word >> 31;
                (
                    index(word & 0xFFFF_FFFF),
                    index(word >> 32),
                    1 + (word >> 16) % 5_000,
                )
            }
        }
    }
}

/// Which blocks write their body before the certificate. A node always does for large blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EarlyBody {
    On,
    Off,
    /// Both ways in one process, as on, off, off, on, so that slow drift affects both alike.
    Alternate,
}

impl EarlyBody {
    fn writes(self, rep: usize) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
            Self::Alternate => matches!(rep % 4, 0 | 3),
        }
    }
}

struct Options {
    profile: BlockProfile,
    sizes: Vec<usize>,
    workloads: Vec<Workload>,
    reps: usize,
    warmup_size: usize,
    payers: usize,
    json: Option<PathBuf>,
    label: String,
    threads: bool,
    settle_max_ms: u64,
    early_body: EarlyBody,
    history_bytes: usize,
    sample_dir: Option<PathBuf>,
    sample_phases: Vec<String>,
    sample_size: usize,
    sample_interval_ms: u64,
}

impl Options {
    /// Keep appended results distinguishable even when both profiles run the same size.
    fn json_header(&self, kind: &str) -> Map {
        let mut object = Map::new();
        object.insert("kind".into(), Value::from(kind));
        object.insert("schema".into(), Value::from(SCHEMA));
        object.insert("label".into(), Value::from(self.label.as_str()));
        object.insert(
            "max_inputs".into(),
            Value::from(self.profile.max_inputs.get()),
        );
        object.insert(
            "cadence_ms".into(),
            Value::from(self.profile.cadence_ms.get()),
        );
        object
    }
}

const USAGE: &str = "\
transfer_pipeline_bench: in-process per-phase CPU of one validator on paid-transfer blocks

OPTIONS
  --one-second          sign genesis for 20000 inputs at 1000 ms instead of 2048 at 100 ms
  --sizes LIST          block sizes (signed transfers), default 1,64,512,2048 or 20000 with --one-second
  --workloads LIST      disjoint, shared and mixed (default disjoint,shared)
  --reps N              measured blocks per (size, workload), default 3
  --warmup N            unmeasured warm-up block size per workload, default 512 (0: none)
  --payers N            funded payers, default 128 (qualification shape)
  --json PATH           append one JSON object per block and the summary to PATH
  --label TEXT          label copied into every JSON line (for A/B runs)
  --no-threads          skip per-thread CPU snapshots (lower overhead on 1-input blocks)
  --settle-max-ms N     longest wait for background threads after publication, default 5000
  --early-body MODE     on (default, as a node), off, or alternate (on, off, off, on by repetition)
  --history-bytes N     `kura.transaction_history_bytes`, default 0 (the shipped limit, about 60 full blocks)
  --sample-dir DIR      run /usr/bin/sample during selected phases (perturbs timings)
  --sample-phases LIST  phases to sample, default assemble,availability,execute,prepare,append,publish
  --sample-size N       sample only blocks of this size, default to the signed input limit
  --sample-interval-ms N  sampler interval, default 10
";

/// Parse command-line flags (without the program name); `--help` prints usage and exits.
fn parse_options(mut args: impl Iterator<Item = String>) -> Options {
    let mut sample_size = None;
    let mut options = Options {
        profile: DEFAULT_PROFILE,
        sizes: Vec::new(),
        workloads: vec![Workload::Disjoint, Workload::Shared],
        reps: 3,
        warmup_size: 512,
        payers: DEFAULT_PAYERS,
        json: None,
        label: String::new(),
        threads: true,
        settle_max_ms: 5_000,
        early_body: EarlyBody::On,
        history_bytes: 0,
        sample_dir: None,
        sample_phases: [
            "assemble",
            "availability",
            "execute",
            "prepare",
            "append",
            "publish",
        ]
        .map(str::to_owned)
        .to_vec(),
        sample_size: 0,
        sample_interval_ms: 10,
    };
    let number = |value: Option<String>, flag: &str| -> usize {
        value
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("{flag} needs a non-negative integer"))
    };
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--help" | "-h" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--one-second" => options.profile = ONE_SECOND,
            "--sizes" => {
                options.sizes = args
                    .next()
                    .expect("--sizes LIST")
                    .split(',')
                    .map(|s| s.trim().parse().expect("block size"))
                    .collect();
            }
            "--workloads" => {
                options.workloads = args
                    .next()
                    .expect("--workloads LIST")
                    .split(',')
                    .map(|s| match s.trim() {
                        "disjoint" => Workload::Disjoint,
                        "shared" => Workload::Shared,
                        "mixed" => Workload::Mixed,
                        other => panic!("unknown workload {other}"),
                    })
                    .collect();
            }
            "--reps" => options.reps = number(args.next(), "--reps"),
            "--warmup" => options.warmup_size = number(args.next(), "--warmup"),
            "--payers" => options.payers = number(args.next(), "--payers"),
            "--json" => options.json = Some(PathBuf::from(args.next().expect("--json PATH"))),
            "--label" => options.label = args.next().expect("--label TEXT"),
            "--no-threads" => options.threads = false,
            "--settle-max-ms" => {
                options.settle_max_ms = number(args.next(), "--settle-max-ms") as u64;
            }
            "--early-body" => {
                options.early_body = match args.next().as_deref() {
                    Some("on") => EarlyBody::On,
                    Some("off") => EarlyBody::Off,
                    Some("alternate") => EarlyBody::Alternate,
                    other => panic!("--early-body needs on, off or alternate, not {other:?}"),
                };
            }
            "--history-bytes" => options.history_bytes = number(args.next(), "--history-bytes"),
            "--sample-dir" => {
                options.sample_dir = Some(PathBuf::from(args.next().expect("--sample-dir DIR")));
            }
            "--sample-phases" => {
                options.sample_phases = args
                    .next()
                    .expect("--sample-phases LIST")
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .collect();
            }
            "--sample-size" => sample_size = Some(number(args.next(), "--sample-size")),
            "--sample-interval-ms" => {
                options.sample_interval_ms = number(args.next(), "--sample-interval-ms") as u64;
            }
            other => panic!("unknown option {other}\n{USAGE}"),
        }
    }
    let limit = options.profile.max_inputs.get() as usize;
    if options.sizes.is_empty() {
        options.sizes = if options.profile == ONE_SECOND {
            vec![limit]
        } else {
            vec![1, 64, 512, limit]
        };
    }
    options.sample_size = sample_size.unwrap_or(limit);
    assert!(
        (1..=limit).contains(&options.sample_size),
        "--sample-size must be between 1 and {limit}"
    );
    assert!(
        options
            .sizes
            .iter()
            .chain([&options.warmup_size])
            .all(|n| *n <= limit),
        "block sizes are limited to the signed {limit} inputs"
    );
    assert!(
        options.sizes.iter().all(|n| *n > 0),
        "block sizes must be positive"
    );
    assert!(options.payers >= 2, "at least two payers");
    assert!(options.reps > 0, "at least one measured repetition");
    options
}

// ---------------------------------------------------------------------------------------------
// CPU clocks and per-thread accounting.

/// One thread's cumulative CPU at a mark.
#[derive(Clone, Debug)]
struct ThreadCpu {
    id: u64,
    name: String,
    cpu_ns: u64,
    running: bool,
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Mach thread inspection and POSIX clocks have no safe std equivalent.
mod clocks {
    use super::ThreadCpu;

    unsafe extern "C" {
        fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> i32;
    }

    fn clock_ns(clock: libc::clockid_t) -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid out pointer for the duration of the call.
        let rc = unsafe { libc::clock_gettime(clock, &raw mut ts) };
        assert_eq!(rc, 0, "clock_gettime");
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }

    pub fn available() -> bool {
        true
    }

    pub fn thread_ns() -> u64 {
        clock_ns(libc::CLOCK_THREAD_CPUTIME_ID)
    }

    pub fn process_ns() -> u64 {
        clock_ns(libc::CLOCK_PROCESS_CPUTIME_ID)
    }

    pub fn current_thread_id() -> u64 {
        let mut id = 0_u64;
        // SAFETY: a null thread selects the calling thread; `id` is a valid out pointer.
        let rc = unsafe { libc::pthread_threadid_np(0, &raw mut id) };
        assert_eq!(rc, 0, "pthread_threadid_np");
        id
    }

    pub fn load_average() -> [f64; 3] {
        let mut load = [0.0_f64; 3];
        // SAFETY: `load` has room for the three requested samples.
        let n = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
        if n != 3 {
            return [f64::NAN; 3];
        }
        load
    }

    pub fn max_rss_bytes() -> u64 {
        // SAFETY: `usage` is a valid out pointer; zeroed rusage is a valid initial value.
        unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            if libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) != 0 {
                return 0;
            }
            usage.ru_maxrss as u64
        }
    }

    /// Cumulative (major, minor) page faults of this process. Major faults needed I/O, which
    /// on a swapping host includes page-ins that inflate CPU time.
    pub fn faults() -> (u64, u64) {
        // SAFETY: `usage` is a valid out pointer; zeroed rusage is a valid initial value.
        unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            if libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) != 0 {
                return (0, 0);
            }
            (usage.ru_majflt as u64, usage.ru_minflt as u64)
        }
    }

    /// Host swap in use (MiB), from `vm.swapusage`.
    pub fn swap_used_mib() -> f64 {
        // SAFETY: the out buffer is a correctly sized `xsw_usage`; the name is NUL-terminated.
        unsafe {
            let mut usage: libc::xsw_usage = std::mem::zeroed();
            let mut len = std::mem::size_of::<libc::xsw_usage>();
            if libc::sysctlbyname(
                c"vm.swapusage".as_ptr(),
                (&raw mut usage).cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            ) != 0
            {
                return f64::NAN;
            }
            usage.xsu_used as f64 / (1024.0 * 1024.0)
        }
    }

    /// System-wide free memory percentage (`memory_pressure`'s figure,
    /// `kern.memorystatus_level`).
    pub fn memory_free_percent() -> f64 {
        // SAFETY: the out buffer is a correctly sized `c_int`; the name is NUL-terminated.
        unsafe {
            let mut level: libc::c_int = 0;
            let mut len = std::mem::size_of::<libc::c_int>();
            if libc::sysctlbyname(
                c"kern.memorystatus_level".as_ptr(),
                (&raw mut level).cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            ) != 0
            {
                return f64::NAN;
            }
            f64::from(level)
        }
    }

    /// Cumulative user+system CPU, name and run state of every thread in this task.
    pub fn threads() -> Vec<ThreadCpu> {
        let mut out = Vec::new();
        // SAFETY: Mach calls receive valid out pointers; every returned thread send right and
        // the returned array are released exactly once below.
        unsafe {
            #[allow(deprecated)] // `mach2` is not a dependency; libc's binding is the same call.
            let task = libc::mach_task_self();
            let mut list: libc::thread_act_array_t = std::ptr::null_mut();
            let mut count: libc::mach_msg_type_number_t = 0;
            if libc::task_threads(task, &raw mut list, &raw mut count) != libc::KERN_SUCCESS {
                return out;
            }
            let threads = std::slice::from_raw_parts(list, count as usize);
            for &thread in threads {
                let mut ident: libc::thread_identifier_info = std::mem::zeroed();
                let mut ident_count = libc::THREAD_IDENTIFIER_INFO_COUNT;
                let ident_ok = libc::thread_info(
                    thread,
                    libc::THREAD_IDENTIFIER_INFO as libc::thread_flavor_t,
                    (&raw mut ident).cast(),
                    &raw mut ident_count,
                ) == libc::KERN_SUCCESS;
                let mut extended: libc::thread_extended_info = std::mem::zeroed();
                let mut extended_count = libc::THREAD_EXTENDED_INFO_COUNT;
                let extended_ok = libc::thread_info(
                    thread,
                    libc::THREAD_EXTENDED_INFO as libc::thread_flavor_t,
                    (&raw mut extended).cast(),
                    &raw mut extended_count,
                ) == libc::KERN_SUCCESS;
                if ident_ok && extended_ok {
                    let name = std::ffi::CStr::from_ptr(extended.pth_name.as_ptr())
                        .to_string_lossy()
                        .into_owned();
                    out.push(ThreadCpu {
                        id: ident.thread_id,
                        name: if name.is_empty() {
                            "(unnamed)".to_owned()
                        } else {
                            name
                        },
                        cpu_ns: extended
                            .pth_user_time
                            .saturating_add(extended.pth_system_time),
                        // TH_STATE_RUNNING: running or runnable.
                        running: extended.pth_run_state == 1,
                    });
                }
                mach_port_deallocate(task, thread);
            }
            libc::vm_deallocate(
                task,
                list as libc::vm_address_t,
                std::mem::size_of_val(threads) as libc::vm_size_t,
            );
        }
        out
    }

    /// Ask a sampler child to stop and write its report.
    pub fn interrupt(pid: u32) {
        // SAFETY: plain signal delivery to our own child process.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGINT);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod clocks {
    //! Portable stub: CPU clocks are reported as unavailable (wall time only).
    use super::ThreadCpu;
    pub fn available() -> bool {
        false
    }
    pub fn thread_ns() -> u64 {
        0
    }
    pub fn process_ns() -> u64 {
        0
    }
    pub fn current_thread_id() -> u64 {
        0
    }
    pub fn load_average() -> [f64; 3] {
        [f64::NAN; 3]
    }
    pub fn max_rss_bytes() -> u64 {
        0
    }
    pub fn faults() -> (u64, u64) {
        (0, 0)
    }
    pub fn swap_used_mib() -> f64 {
        f64::NAN
    }
    pub fn memory_free_percent() -> f64 {
        f64::NAN
    }
    pub fn threads() -> Vec<ThreadCpu> {
        Vec::new()
    }
    pub fn interrupt(_pid: u32) {}
}

/// Clock readings at a phase boundary.
#[derive(Clone)]
struct Mark {
    wall: Instant,
    thread_ns: u64,
    process_ns: u64,
    major_faults: u64,
    minor_faults: u64,
    threads: Vec<ThreadCpu>,
}

fn mark(with_threads: bool) -> Mark {
    let wall = Instant::now();
    let thread_ns = clocks::thread_ns();
    let process_ns = clocks::process_ns();
    let (major_faults, minor_faults) = clocks::faults();
    let threads = if with_threads {
        clocks::threads()
    } else {
        Vec::new()
    };
    Mark {
        wall,
        thread_ns,
        process_ns,
        major_faults,
        minor_faults,
        threads,
    }
}

/// One phase measurement.
#[derive(Clone, Debug, Default)]
struct PhaseSample {
    wall_ms: f64,
    thread_cpu_ms: f64,
    process_cpu_ms: f64,
    max_thread_cpu_ms: f64,
    max_thread: String,
    /// Process page faults that needed I/O (page-ins) and that did not.
    major_faults: u64,
    minor_faults: u64,
    /// CPU per thread name (summed over threads sharing the name), descending.
    by_name: Vec<(String, f64, usize)>,
}

impl PhaseSample {
    /// Preserve every measured group so a busy State thread cannot displace a worker
    /// from the pool total computed from the JSON record.
    fn thread_groups_json(&self) -> Value {
        Value::Array(
            self.by_name
                .iter()
                .map(|(name, cpu, count)| {
                    Value::Array(vec![
                        Value::from(name.as_str()),
                        Value::from(*cpu),
                        Value::from(*count),
                    ])
                })
                .collect(),
        )
    }
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

fn phase(a: &Mark, b: &Mark) -> PhaseSample {
    let before: HashMap<u64, u64> = a.threads.iter().map(|t| (t.id, t.cpu_ns)).collect();
    let mut grouped: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    let mut max = (0.0_f64, String::new());
    for thread in &b.threads {
        let delta = thread
            .cpu_ns
            .saturating_sub(before.get(&thread.id).copied().unwrap_or(0));
        if delta == 0 {
            continue;
        }
        let delta = ms(delta);
        let entry = grouped.entry(thread.name.clone()).or_insert((0.0, 0));
        entry.0 += delta;
        entry.1 += 1;
        if delta > max.0 {
            max = (delta, thread.name.clone());
        }
    }
    let mut by_name: Vec<_> = grouped
        .into_iter()
        .map(|(name, (cpu, count))| (name, cpu, count))
        .collect();
    by_name.sort_by(|x, y| y.1.total_cmp(&x.1));
    PhaseSample {
        wall_ms: (b.wall - a.wall).as_secs_f64() * 1e3,
        thread_cpu_ms: ms(b.thread_ns.saturating_sub(a.thread_ns)),
        process_cpu_ms: ms(b.process_ns.saturating_sub(a.process_ns)),
        max_thread_cpu_ms: max.0,
        max_thread: max.1,
        major_faults: b.major_faults.saturating_sub(a.major_faults),
        minor_faults: b.minor_faults.saturating_sub(a.minor_faults),
        by_name,
    }
}

/// Wait until no thread other than the caller is runnable (three consecutive 5 ms polls), or
/// until `max_ms`. Returns whether the process went quiet.
fn settle(max_ms: u64) -> bool {
    if !clocks::available() {
        std::thread::sleep(Duration::from_millis(50));
        return false;
    }
    let me = clocks::current_thread_id();
    let deadline = Instant::now() + Duration::from_millis(max_ms);
    let mut quiet = 0;
    while Instant::now() < deadline {
        let busy = clocks::threads()
            .iter()
            .any(|thread| thread.id != me && thread.running);
        quiet = if busy { 0 } else { quiet + 1 };
        if quiet >= 3 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

// ---------------------------------------------------------------------------------------------
// Optional `sample` profiling of selected phases.

struct Sampler {
    child: Child,
    path: PathBuf,
    /// The lines `sample` prints after its first one.
    progress: Receiver<String>,
}

/// How long to wait for sampling to finish before repeating an early interrupt.
const SAMPLER_COMPLETION_WAIT: Duration = Duration::from_millis(200);

/// Whether a line printed by `sample` says it has stopped sampling and is writing its report.
fn sampling_completed(line: &str) -> bool {
    line.trim_start().starts_with("Sampling completed")
}

fn start_sampler(dir: &std::path::Path, name: &str, interval_ms: u64) -> Option<Sampler> {
    std::fs::create_dir_all(dir).expect("sample directory");
    let path = dir.join(format!("{name}.sample.txt"));
    // With -file, sample can report attachment and completion on stderr.
    // Drain both streams in order or the first read can wait for the full hour.
    let (progress_reader, progress_writer) = std::io::pipe().ok()?;
    let child = Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg("3600")
        .arg(interval_ms.to_string())
        .arg("-mayDie")
        .arg("-file")
        .arg(&path)
        .stdout(progress_writer.try_clone().ok()?)
        .stderr(progress_writer)
        .spawn()
        .ok()?;
    // `sample` prints "Sampling process ..." once it is attached.
    let mut line = String::new();
    let mut reader = BufReader::new(progress_reader);
    let _ = reader.read_line(&mut line);
    let (lines, progress) = mpsc::channel();
    std::thread::spawn(move || {
        let mut next = String::new();
        while reader.read_line(&mut next).unwrap_or(0) > 0 {
            // The receiver is gone once the sampler was stopped; keep draining the pipe.
            let _ = lines.send(std::mem::take(&mut next));
        }
    });
    Some(Sampler {
        child,
        path,
        progress,
    })
}

/// Stop `sample` and wait until it has written its report.
///
/// During startup `sample` can print `[Interrupted]` and still collect for the full hour.
/// Repeat the stop request until sampling completes or the progress stream closes.
/// Once symbol processing starts, wait for the complete report without interrupting it.
fn stop_sampler(mut sampler: Sampler) -> PathBuf {
    'interrupt: loop {
        clocks::interrupt(sampler.child.id());
        let deadline = Instant::now() + SAMPLER_COMPLETION_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match sampler.progress.recv_timeout(left) {
                Ok(line) if sampling_completed(&line) => break 'interrupt,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => continue 'interrupt,
                Err(RecvTimeoutError::Disconnected) => break 'interrupt,
            }
        }
    }
    let _ = sampler.child.wait();
    sampler.path
}

// ---------------------------------------------------------------------------------------------
// Fixture: genesis, payers and signed transfers.

fn principal() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("nativepayment", "universal").expect("benchmark domain"),
        "principal".parse().expect("principal name"),
    )
}

fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .expect("canonical fee asset")
}

struct Pair {
    payer: AccountId,
    signer: KeyPair,
    payee: AccountId,
}

fn pairs(count: usize) -> Vec<Pair> {
    (0..count)
        .map(|i| {
            // Same seeds as the four-validator benchmark (`transfer_throughput.rs`).
            let signer = KeyPair::try_from_seed(
                format!("transfer-benchmark/payer/{i}").into_bytes(),
                Algorithm::Ed25519,
            )
            .expect("payer key");
            let payee = KeyPair::try_from_seed(
                format!("transfer-benchmark/payee/{i}").into_bytes(),
                Algorithm::Ed25519,
            )
            .expect("payee key");
            Pair {
                payer: AccountId::new(signer.public_key().clone()),
                signer,
                payee: AccountId::new(payee.public_key().clone()),
            }
        })
        .collect()
}

fn fee_sink() -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![0xFE; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

/// The signed genesis of the benchmark: the selected block parameters and cadence, the
/// paid benchmark's root fee policy, and every payer and payee registered and funded.
fn genesis_config(pairs: &[Pair], profile: BlockProfile) -> TestChainConfig {
    let mut config = TestChainConfig::new(World::new(), GENESIS_MS);
    config.genesis_block_cadence_ms = profile.cadence_ms;
    let block = BlockParameters::throughput_benchmark(profile.max_inputs)
        .expect("coherent benchmark output and FASTPQ source limits");
    config
        .genesis_parameters
        .extend(block.parameters().map(Parameter::Block));
    // Same root fee policy as `native_payment_network::builder`: one unit per transaction.
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = fee_asset();
    fees.fee_sink_account_id = fee_sink();
    fees.base_fee = 1_u32.into();
    fees.per_byte_fee = 0_u32.into();
    fees.per_instruction_fee = 0_u32.into();
    fees.per_gas_unit_fee = 0_u32.into();
    config.genesis_parameters.push(Parameter::Custom(
        fees.into_custom_parameter().expect("fee policy parameter"),
    ));
    // An explicit account registration costs about 33,000 gas, so registering every payer and
    // payee would exceed the genesis block's gas ceiling. As in the four-validator benchmark
    // (`transfer_throughput.rs`), accounts are created by their first receipt, here under a
    // signed quota sized for the one genesis funding transaction. Genesis parameters are
    // applied by the transaction before the funding instructions.
    config.genesis_parameters.push(Parameter::Custom(
        AccountAdmissionPolicy {
            max_implicit_creations_per_tx: Some(
                u32::try_from(pairs.len() * 2).expect("benchmark account count"),
            ),
            ..AccountAdmissionPolicy::default()
        }
        .into_custom_parameter(),
    ));
    let mut instructions: Vec<InstructionBox> = vec![
        Register::domain(Domain::new(
            DomainId::try_new("nativepayment", "universal").expect("benchmark domain"),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            principal(),
            "Payment principal",
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            fee_asset(),
            "Canonical payment fee asset",
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Register::account(Account::new(fee_sink())).into(),
    ];
    for pair in pairs {
        instructions.push(
            Mint::asset_quantity(PAYER_FUNDS, AssetId::of(principal(), pair.payer.clone())).into(),
        );
        instructions.push(
            Mint::asset_quantity(PAYER_FUNDS, AssetId::of(fee_asset(), pair.payer.clone())).into(),
        );
        // Recipients already hold the principal, as in the funded network benchmark.
        instructions
            .push(Mint::asset_quantity(1_u32, AssetId::of(principal(), pair.payee.clone())).into());
    }
    config.genesis_instructions = instructions;
    config
}

/// Recipient and amount of the sole transfer that a benchmark input signs.
fn transferred(signed: &SignedTransaction) -> (AccountId, Quantity) {
    let Executable::Instructions(list) = signed.instructions() else {
        panic!("benchmark input has no instruction list");
    };
    let [instruction] = list.as_ref() else {
        panic!("benchmark input has {} instructions", list.len());
    };
    let any = instruction.as_any();
    let transfer = match any.downcast_ref::<TransferBox>() {
        Some(TransferBox::Asset(transfer)) => transfer,
        _ => any
            .downcast_ref::<TransferAsset>()
            .expect("benchmark input is an asset transfer"),
    };
    (transfer.destination.clone(), transfer.object.clone())
}

/// Expected State, updated from every verified block.
struct Ledger {
    balances: HashMap<AssetId, Quantity>,
    fee_supply: Quantity,
    principal_supply: Quantity,
}

struct Bench {
    chain: CertifiedTestChain,
    pairs: Vec<Pair>,
    ledger: Ledger,
    nonce: u32,
    next_payer: usize,
    options: Options,
    json: Option<File>,
    records: Vec<BlockRecord>,
    mark_overhead_us: f64,
}

struct BlockRecord {
    workload: Workload,
    n: usize,
    rep: usize,
    measured: bool,
    /// The append found this block's body in place and wrote only its certificate.
    early_body: bool,
    phases: Vec<(&'static str, PhaseSample)>,
}

impl BlockRecord {
    /// Count each page fault once. The acknowledgement is a prefix of publication.
    fn faults(&self) -> (u64, u64) {
        self.phases
            .iter()
            .filter(|(name, _)| *name != "publish_ack")
            .fold((0, 0), |(major, minor), (_, phase)| {
                (major + phase.major_faults, minor + phase.minor_faults)
            })
    }

    fn get(&self, name: &str) -> &PhaseSample {
        &self
            .phases
            .iter()
            .find(|(n, _)| *n == name)
            .expect("phase")
            .1
    }

    /// (process CPU ms, wall ms) of a phase or derived quantity.
    fn value(&self, name: &str) -> (f64, f64) {
        let p = |n: &str| {
            let s = self.get(n);
            (s.process_cpu_ms, s.wall_ms)
        };
        let add = |a: (f64, f64), b: (f64, f64)| (a.0 + b.0, a.1 + b.1);
        let sub = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0, a.1 - b.1);
        match name {
            "prepare_net" => sub(p("prepare"), p("qc_probe")),
            "publish_worker" => p("publish_ack"),
            "V_build_to_certificate" => add(
                add(p("assemble"), p("availability")),
                add(p("execute"), p("qc_probe")),
            ),
            "D_post_certificate" => add(
                add(self.value("prepare_net"), p("append")),
                add(self.value("publish_worker"), p("async_tail")),
            ),
            "block_path" => add(
                self.value("V_build_to_certificate"),
                self.value("D_post_certificate"),
            ),
            "admission_plus_block_path" => add(p("admission"), self.value("block_path")),
            phase => p(phase),
        }
    }
}

impl Bench {
    fn start(options: Options) -> Self {
        let pairs = pairs(options.payers);
        let config = genesis_config(&pairs, options.profile);
        let chain = CertifiedTestChain::start(config)
            .unwrap_or_else(|failure| panic!("benchmark genesis did not start: {failure:?}"));
        if let Some(bytes) = NonZeroUsize::new(options.history_bytes) {
            chain
                .kura()
                .set_transaction_history_bytes_for_testing(bytes);
        }
        let mut balances = HashMap::new();
        for pair in &pairs {
            balances.insert(
                AssetId::of(principal(), pair.payer.clone()),
                Quantity::from(PAYER_FUNDS),
            );
            balances.insert(
                AssetId::of(fee_asset(), pair.payer.clone()),
                Quantity::from(PAYER_FUNDS),
            );
            balances.insert(
                AssetId::of(principal(), pair.payee.clone()),
                Quantity::from(1_u32),
            );
        }
        let (fee_supply, principal_supply) = {
            let view = chain.state().view();
            let parameters = view.world().parameters();
            let block = parameters.block();
            assert_eq!(
                parameters.sumeragi().block_cadence_ms(),
                options.profile.cadence_ms
            );
            assert_eq!(
                block.max_transactions(),
                NonZeroU64::from(options.profile.max_inputs)
            );
            assert_eq!(
                block
                    .fastpq_source()
                    .maximum_network_inputs(block.execution_output())
                    .expect("committed FASTPQ input capacity"),
                options.profile.max_inputs.get()
            );
            (
                view.world()
                    .asset_total_amount(&fee_asset())
                    .expect("fee supply"),
                view.world()
                    .asset_total_amount(&principal())
                    .expect("principal supply"),
            )
        };
        let json = options.json.as_ref().map(|path| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .expect("open --json output")
        });
        let overhead = {
            let a = mark(options.threads);
            let mut last = a.wall;
            for _ in 0..20 {
                last = mark(options.threads).wall;
            }
            (last - a.wall).as_secs_f64() * 1e6 / 20.0
        };
        let bench = Self {
            chain,
            pairs,
            ledger: Ledger {
                balances,
                fee_supply,
                principal_supply,
            },
            nonce: 0,
            next_payer: 0,
            options,
            json,
            records: Vec::new(),
            mark_overhead_us: overhead,
        };
        bench.verify_ledger();
        bench
    }

    fn sign_block(
        &mut self,
        workload: Workload,
        n: usize,
        created: Duration,
    ) -> Vec<SignedTransaction> {
        let network_id = self.chain.network_id();
        let fee = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset(),
                Quantity::one(),
            )],
            None,
        );
        let principal = principal();
        (0..n)
            .map(|_| {
                let (payer, payee, amount) =
                    workload.payment(self.next_payer as u64, self.pairs.len());
                let (pair, payee) = (&self.pairs[payer], &self.pairs[payee].payee);
                self.next_payer += 1;
                self.nonce += 1;
                let mut tx = TransactionBuilder::new(network_id, pair.payer.clone(), fee.clone())
                    .with_instructions([Transfer::asset_quantity(
                        AssetId::of(principal.clone(), pair.payer.clone()),
                        amount,
                        payee.clone(),
                    )]);
                tx.set_nonce(NonZeroU32::new(self.nonce).expect("nonce"));
                tx.set_creation_time(created);
                tx.set_ttl(Duration::from_secs(3600));
                tx.sign(pair.signer.private_key())
            })
            .collect()
    }

    fn sampled(&self, n: usize, measured: bool, phase: &str) -> bool {
        measured
            && self.options.sample_dir.is_some()
            && n == self.options.sample_size
            && self.options.sample_phases.iter().any(|p| p == phase)
    }

    /// Build, execute, certify, append and publish one block of `n` signed transfers, timing
    /// every phase, then verify it (untimed).
    fn run_block(&mut self, workload: Workload, n: usize, rep: usize, measured: bool) {
        let threads = self.options.threads;
        let settle_max = self.options.settle_max_ms;
        let height = self.chain.height() + 1;
        let parent_time = self
            .chain
            .committed(self.chain.height())
            .block()
            .header()
            .creation_time();
        let cadence = Duration::from_millis(self.options.profile.cadence_ms.get());
        let block_time = parent_time + cadence;
        let signed_at = block_time
            .checked_sub(Duration::from_millis(1))
            .expect("block time is its parent's plus the block cadence");
        let txs = self.sign_block(workload, n, signed_at);
        let admitted_inputs = txs.clone();
        let network_id = self.chain.network_id();
        let (max_clock_drift, limits, parent) = {
            let view = self.chain.state().view();
            let parameters = view.world().parameters();
            (
                parameters.sumeragi().max_clock_drift(),
                parameters.transaction(),
                view.latest_block()
                    .expect("parent read")
                    .expect("applied parent"),
            )
        };
        let policy = self
            .chain
            .state()
            .transaction_admission_parameters()
            .require_crypto_policy()
            .expect("committed crypto policy")
            .clone();
        let (_clock, time_source) = TimeSource::new_mock(block_time);
        let early = self.options.early_body.writes(rep);
        if !early || self.options.early_body == EarlyBody::Alternate {
            // The default size limit applies again after `Some` of the store's own minimum.
            self.chain
                .kura()
                .set_smallest_early_body_for_testing(early.then_some(EARLY_BODY_BYTES));
        }
        let finished = self.chain.kura().early_bodies_finished_for_testing();
        let label = format!("{}-n{n}-r{rep}-h{height}", workload.label());
        let sample_dir = self.options.sample_dir.clone();
        let interval = self.options.sample_interval_ms;
        let begin = |bench: &Self, phase: &str| -> Option<Sampler> {
            if bench.sampled(n, measured, phase) {
                start_sampler(
                    sample_dir.as_deref().expect("sample dir"),
                    &format!("{label}-{phase}"),
                    interval,
                )
            } else {
                None
            }
        };
        let end = |sampler: Option<Sampler>| {
            if let Some(sampler) = sampler {
                let path = stop_sampler(sampler);
                eprintln!("sample_written={}", path.display());
            }
        };
        settle(settle_max);

        let mut marks: Vec<Mark> = Vec::with_capacity(2 * PHASES.len());
        // qc_probe: the fixture's three BLS Commit signatures and aggregation for this height,
        // over placeholder hashes; `prepare` repeats this work for the real certificate.
        let s = begin(self, "qc_probe");
        marks.push(mark(threads));
        let _probe = self
            .chain
            .commit_qc(height, Hash32::ZERO, Hash32::ZERO, Signers::Quorum);
        marks.push(mark(threads));
        end(s);

        // admission: stateless acceptance (signatures, limits, clock) as ingress performs it.
        let s = begin(self, "admission");
        let m = mark(threads);
        let accepted: Vec<AcceptedTransaction<'static>> = admitted_inputs
            .into_iter()
            .map(|tx| {
                AcceptedTransaction::accept_with_time_source(
                    tx,
                    &network_id,
                    max_clock_drift,
                    limits,
                    &policy,
                    &time_source,
                )
                .expect("benchmark transfer is admitted")
            })
            .collect();
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);

        // assemble: the leader's production payload assembler over the accepted inputs.
        let s = begin(self, "assemble");
        let m = mark(threads);
        let proposal = payload::assemble(
            self.chain.state(),
            Assembly {
                parent: &parent,
                view: 0,
                cadence,
                proposed_time: Duration::ZERO,
            },
            &accepted,
        )
        .expect("payload assembly");
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);
        drop(accepted);
        drop(parent);
        assert_eq!(
            proposal.header().creation_time(),
            block_time,
            "canonical block time"
        );

        // availability: native RS16 authoring of the charged payload source.
        let s = begin(self, "availability");
        let m = mark(threads);
        let body = self
            .chain
            .author_proposal(proposal, ControlWitness::default());
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);

        let mut pending = {
            let s = begin(self, "execute");
            let m = mark(threads);
            let pending = self
                .chain
                .begin_available_proposal(body)
                .unwrap_or_else(|error| panic!("benchmark block {height} execution: {error}"));
            let m2 = mark(threads);
            end(s);
            marks.push(m);
            marks.push(m2);
            pending
        };
        let samplers_ok = |phase: &str| {
            measured
                && sample_dir.is_some()
                && n == self.options.sample_size
                && self.options.sample_phases.iter().any(|p| p == phase)
        };
        let begin2 = |phase: &str| -> Option<Sampler> {
            if samplers_ok(phase) {
                start_sampler(
                    sample_dir.as_deref().expect("sample dir"),
                    &format!("{label}-{phase}"),
                    interval,
                )
            } else {
                None
            }
        };
        // prepare: commit certificate (fixture signatures) and certified preparation.
        let s = begin2("prepare");
        let m = mark(threads);
        pending
            .prepare(Signers::Quorum)
            .unwrap_or_else(|error| panic!("benchmark block {height} preparation: {error}"));
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);
        // append: durable Kura append of the certified frame.
        let s = begin2("append");
        let m = mark(threads);
        pending
            .append_prepared()
            .unwrap_or_else(|error| panic!("benchmark block {height} append: {error}"));
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);
        // prepare_repeat: the cached preparation `publish` repeats before committing.
        let s = begin2("prepare_repeat");
        let m = mark(threads);
        pending.prepare(Signers::Quorum).unwrap_or_else(|error| {
            panic!("benchmark block {height} repeated preparation: {error}")
        });
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);
        // publish: State publication on the worker, then the fixture's receipt readback.
        let s = begin2("publish");
        let m = mark(threads);
        pending
            .publish_state(Signers::Quorum)
            .unwrap_or_else(|error| panic!("benchmark block {height} publication: {error}"));
        let acknowledged = mark(threads);
        let committed = pending
            .publish(Signers::Quorum)
            .unwrap_or_else(|error| panic!("benchmark block {height} receipt: {error}"));
        let m2 = mark(threads);
        end(s);
        let publication = marks.len();
        marks.push(m);
        marks.push(m2);
        drop(pending);
        // async_tail: background CPU after publication until every other thread is idle.
        let m = mark(threads);
        let quiet = settle(settle_max);
        let m2 = mark(threads);
        marks.push(m);
        marks.push(m2);
        // readback: the canonical-history receipt read `publish` performs after the worker.
        let s = begin2("readback");
        let m = mark(threads);
        let readback = self.chain.committed(height);
        let m2 = mark(threads);
        end(s);
        marks.push(m);
        marks.push(m2);
        marks.push(marks[publication].clone());
        marks.push(acknowledged);

        let phases: Vec<(&'static str, PhaseSample)> = PHASES
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut sample = phase(&marks[2 * i], &marks[2 * i + 1]);
                if *name == "async_tail" {
                    // The calling thread only polls thread states here; report other threads.
                    sample.process_cpu_ms = (sample.process_cpu_ms - sample.thread_cpu_ms).max(0.0);
                }
                (*name, sample)
            })
            .collect();
        drop(marks);
        let (wire_bytes, wire_hash, proof_bytes) =
            self.verify_block(&txs, &committed, &readback, height);
        // The signed proposal limit applies before the results and certificate are attached.
        let proposal_bytes = committed
            .block()
            .resultless_proposal_wire_len()
            .expect("proposal size");
        let max_bytes = self
            .chain
            .state()
            .view()
            .world()
            .parameters()
            .sumeragi()
            .max_block_bytes();
        assert!(
            proposal_bytes <= max_bytes.get() as usize,
            "oversized proposal"
        );
        let record = BlockRecord {
            workload,
            n,
            rep,
            measured,
            early_body: self.chain.kura().early_bodies_finished_for_testing() > finished,
            phases,
        };
        self.emit(
            &record,
            height,
            wire_bytes,
            wire_hash,
            proof_bytes,
            proposal_bytes,
            quiet,
        );
        self.records.push(record);
    }

    /// Independent checks of one published block; panics on any mismatch.
    fn verify_block(
        &mut self,
        txs: &[SignedTransaction],
        committed: &iroha_core::sumeragi::certified_chain::CommittedBlock,
        readback: &iroha_core::sumeragi::certified_chain::CommittedBlock,
        height: u64,
    ) -> (usize, Hash, usize) {
        let block = committed.block();
        assert_eq!(committed.height(), height);
        assert_eq!(block.network_entrypoint_count(), txs.len(), "block inputs");
        let expected: HashMap<_, usize> = txs
            .iter()
            .enumerate()
            .map(|(i, tx)| (tx.hash(), i))
            .collect();
        let mut seen = vec![false; txs.len()];
        let fee_def = fee_asset();
        for (index, entry) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(signed) = entry else {
                panic!("block {height} input {index} is not an external transfer");
            };
            let hash = signed.hash();
            let offer = *expected
                .get(&hash)
                .unwrap_or_else(|| panic!("unexpected input {hash} in block {height}"));
            assert!(!seen[offer], "duplicate input {hash}");
            seen[offer] = true;
            signed
                .verify_signature()
                .unwrap_or_else(|error| panic!("input {hash} signature: {error:?}"));
            let (_, output) = block
                .network_execution_output_at(u32::try_from(index).expect("index"))
                .unwrap_or_else(|| panic!("missing output for input {index}"));
            assert!(
                output.result().is_ok(),
                "transfer {hash} rejected: {:?}",
                output.result()
            );
            let fee = output
                .result()
                .nexus_fee_receipt()
                .unwrap_or_else(|| panic!("transfer {hash} has no fee receipt"));
            assert!(
                fee.source_id == *hash.as_ref()
                    && fee.block_height == height
                    && fee.fee_asset_id == fee_def
                    && fee.fee_amount == Quantity::one()
                    && fee.debit_source == FeeDebitSource::Account(signed.authority().clone())
                    && fee.settlement == NexusFeeSettlementV1::Burn,
                "unexpected fee outcome for {hash}: {fee:?}"
            );
            let payer = signed.authority().clone();
            // The block must carry the exact original signature, so its own
            // instruction states the recipient and amount this ledger expects.
            assert_eq!(signed, &txs[offer], "input {hash} differs from its offer");
            let (payee, amount) = transferred(signed);
            let ledger = &mut self.ledger;
            for (asset, quantity, credit) in [
                (AssetId::of(principal(), payer.clone()), &amount, false),
                (
                    AssetId::of(fee_def.clone(), payer.clone()),
                    &Quantity::one(),
                    false,
                ),
                (AssetId::of(principal(), payee), &amount, true),
            ] {
                let balance = ledger.balances.get_mut(&asset).expect("tracked balance");
                *balance = if credit {
                    balance.checked_add(quantity).expect("credit")
                } else {
                    balance.checked_sub(quantity).expect("debit")
                };
            }
            ledger.fee_supply = ledger
                .fee_supply
                .checked_sub(&Quantity::one())
                .expect("fee burn");
        }
        assert!(
            seen.iter().all(|s| *s),
            "every signed transfer is in the block"
        );
        let wire = block.encode_wire().expect("certified block wire");
        assert!(
            wire.len() <= iroha_data_model::sumeragi_finality::MAX_FINALITY_BLOCK_BYTES,
            "executed block exceeds the authenticated finality wire limit"
        );
        let reread = readback.block().encode_wire().expect("readback wire");
        assert_eq!(wire, reread, "canonical-history readback differs");
        assert_eq!(readback.core_hash(), committed.core_hash());
        assert_eq!(readback.result(), committed.result());
        self.verify_ledger();
        // Compare the complete certificate and results across builds outside the timed path.
        (
            wire.len(),
            Hash::new(&wire),
            finality_response_bytes(committed, wire),
        )
    }

    fn verify_ledger(&self) {
        let view = self.chain.state().view();
        for (asset, expected) in &self.ledger.balances {
            let entry = view
                .world()
                .asset(asset)
                .unwrap_or_else(|error| panic!("missing balance {asset}: {error:?}"));
            let actual: &Quantity = entry.value().as_ref();
            assert_eq!(actual, expected, "balance of {asset}");
        }
        assert_eq!(
            &view
                .world()
                .asset_total_amount(&fee_asset())
                .expect("fee supply"),
            &self.ledger.fee_supply,
            "fee supply after burns"
        );
        assert_eq!(
            &view
                .world()
                .asset_total_amount(&principal())
                .expect("principal supply"),
            &self.ledger.principal_supply,
            "principal supply is conserved"
        );
    }

    /// Report disjoint page-fault totals and both canonical sizes beside each phase.
    fn emit(
        &mut self,
        record: &BlockRecord,
        height: u64,
        wire_bytes: usize,
        wire_hash: Hash,
        proof_bytes: usize,
        proposal_bytes: usize,
        quiet: bool,
    ) {
        let load = clocks::load_average();
        let swap_mib = clocks::swap_used_mib();
        let memory_free = clocks::memory_free_percent();
        let n = record.n as f64;
        let (history, history_limit) = self.chain.kura().transaction_history_usage_for_testing();
        let (major, minor) = record.faults();
        let paging = major >= MAJOR_FAULT_FLAG;
        println!(
            "block workload={} n={} rep={} height={height} measured={} proposal_bytes={proposal_bytes} wire_bytes={wire_bytes} proof_response_bytes={proof_bytes} load1={:.1} swap_used_mib={swap_mib:.0} memory_free_pct={memory_free:.0} major_faults={major}{} settled={quiet} early_body={} history_bytes={history} history_limit={history_limit}",
            record.workload.label(),
            record.n,
            record.rep,
            record.measured,
            load[0],
            if paging { " PAGING" } else { "" },
            record.early_body,
        );
        println!(
            "  {:<24} {:>10} {:>10} {:>11} {:>11} {:>10} {:>7}  busiest thread",
            "phase", "wall_ms", "thread_ms", "process_ms", "proc_us/tx", "max_thr_ms", "majflt",
        );
        for (name, sample) in &record.phases {
            println!(
                "  {:<24} {:>10.2} {:>10.2} {:>11.2} {:>11.1} {:>10.2} {:>7}  {}",
                name,
                sample.wall_ms,
                sample.thread_cpu_ms,
                sample.process_cpu_ms,
                sample.process_cpu_ms * 1e3 / n,
                sample.max_thread_cpu_ms,
                sample.major_faults,
                sample.max_thread
            );
        }
        for name in DERIVED {
            let (cpu, wall) = record.value(name);
            println!(
                "  {:<24} {:>10.2} {:>10} {:>11.2} {:>11.1}",
                name,
                wall,
                "-",
                cpu,
                cpu * 1e3 / n
            );
        }
        let mut object = self.options.json_header("block");
        object.insert("workload".into(), Value::from(record.workload.label()));
        object.insert("n".into(), Value::from(record.n));
        object.insert("rep".into(), Value::from(record.rep));
        object.insert("measured".into(), Value::from(record.measured));
        object.insert("height".into(), Value::from(height));
        object.insert("wire_bytes".into(), Value::from(wire_bytes));
        object.insert("proof_response_bytes".into(), Value::from(proof_bytes));
        object.insert("wire_hash".into(), Value::from(wire_hash.to_string()));
        object.insert("proposal_bytes".into(), Value::from(proposal_bytes));
        object.insert("settled".into(), Value::from(quiet));
        object.insert("early_body".into(), Value::from(record.early_body));
        object.insert("history_limit".into(), Value::from(history_limit));
        object.insert("load1".into(), Value::from(load[0]));
        object.insert("max_rss_bytes".into(), Value::from(clocks::max_rss_bytes()));
        object.insert("swap_used_mib".into(), Value::from(swap_mib));
        object.insert("memory_free_percent".into(), Value::from(memory_free));
        object.insert("major_faults".into(), Value::from(major));
        object.insert("minor_faults".into(), Value::from(minor));
        object.insert("paging".into(), Value::from(paging));
        let mut phases = Map::new();
        for (name, sample) in &record.phases {
            let mut p = Map::new();
            p.insert("wall_ms".into(), Value::from(sample.wall_ms));
            p.insert("thread_cpu_ms".into(), Value::from(sample.thread_cpu_ms));
            p.insert("process_cpu_ms".into(), Value::from(sample.process_cpu_ms));
            p.insert(
                "max_thread_cpu_ms".into(),
                Value::from(sample.max_thread_cpu_ms),
            );
            p.insert("max_thread".into(), Value::from(sample.max_thread.as_str()));
            p.insert("major_faults".into(), Value::from(sample.major_faults));
            p.insert("minor_faults".into(), Value::from(sample.minor_faults));
            p.insert("threads".into(), sample.thread_groups_json());
            phases.insert((*name).into(), Value::Object(p));
        }
        object.insert("phases".into(), Value::Object(phases));
        let mut derived = Map::new();
        for name in DERIVED {
            let (cpu, wall) = record.value(name);
            let mut d = Map::new();
            d.insert("process_cpu_ms".into(), Value::from(cpu));
            d.insert("wall_ms".into(), Value::from(wall));
            derived.insert(name.into(), Value::Object(d));
        }
        object.insert("derived".into(), Value::Object(derived));
        self.write_json(&Value::Object(object));
    }

    fn write_json(&mut self, value: &Value) {
        let line = norito::json::to_string(value).expect("JSON line");
        println!("JSON {line}");
        if let Some(file) = self.json.as_mut() {
            writeln!(file, "{line}").expect("write --json output");
        }
    }

    /// Median per (workload, n, phase), fixed and marginal least-squares fits per phase, and the
    /// implied serial ceiling.
    fn summary(&mut self) {
        let measured: Vec<&BlockRecord> = self.records.iter().filter(|r| r.measured).collect();
        let mut names: Vec<&str> = PHASES.to_vec();
        names.extend(DERIVED);
        let workloads = self.options.workloads.clone();
        let sizes = self.options.sizes.clone();
        let median = |mut v: Vec<f64>| -> f64 {
            if v.is_empty() {
                return f64::NAN;
            }
            v.sort_by(f64::total_cmp);
            let mid = v.len() / 2;
            if v.len() % 2 == 1 {
                v[mid]
            } else {
                f64::midpoint(v[mid - 1], v[mid])
            }
        };
        let mut summary = self.options.json_header("summary");
        let mut by_workload = Map::new();
        println!();
        println!(
            "SUMMARY median process CPU ms/block (us/transfer); fits over all measured blocks: cpu_ms = fixed + marginal * n"
        );
        for workload in workloads {
            let rows: Vec<&&BlockRecord> =
                measured.iter().filter(|r| r.workload == workload).collect();
            if rows.is_empty() {
                continue;
            }
            print!("{:<26}", format!("[{}] phase", workload.label()));
            for n in &sizes {
                print!(" {:>20}", format!("n={n}"));
            }
            println!(" {:>11} {:>13}", "fixed_ms", "marginal_us");
            let mut phases = Map::new();
            for name in &names {
                let mut cells = Map::new();
                print!("{name:<26}");
                for n in &sizes {
                    let values: Vec<(f64, f64)> = rows
                        .iter()
                        .filter(|r| r.n == *n)
                        .map(|r| r.value(name))
                        .collect();
                    let cpu = median(values.iter().map(|v| v.0).collect());
                    let wall = median(values.iter().map(|v| v.1).collect());
                    print!(
                        " {:>20}",
                        format!("{cpu:.2} ({:.1})", cpu * 1e3 / *n as f64)
                    );
                    let mut cell = Map::new();
                    cell.insert("process_cpu_ms".into(), Value::from(cpu));
                    cell.insert("wall_ms".into(), Value::from(wall));
                    cell.insert(
                        "wall_us_per_transfer".into(),
                        Value::from(wall * 1e3 / *n as f64),
                    );
                    cell.insert(
                        "process_cpu_us_per_transfer".into(),
                        Value::from(cpu * 1e3 / *n as f64),
                    );
                    cell.insert("blocks".into(), Value::from(values.len()));
                    cells.insert(n.to_string(), Value::Object(cell));
                }
                let points: Vec<(f64, f64)> =
                    rows.iter().map(|r| (r.n as f64, r.value(name).0)).collect();
                let (fixed, slope) = fit(&points);
                if slope.is_finite() {
                    println!(" {fixed:>11.2} {:>13.2}", slope * 1e3);
                } else {
                    println!(" {:>11} {:>13}", "-", "-");
                }
                let mut entry = Map::new();
                entry.insert("cells".into(), Value::Object(cells));
                entry.insert("fixed_ms".into(), Value::from(fixed));
                entry.insert("marginal_us".into(), Value::from(slope * 1e3));
                phases.insert((*name).to_owned(), Value::Object(entry));
            }
            // Implied serial ceiling at the largest measured size.
            let largest = *sizes.iter().max().expect("sizes");
            let at = |name: &str| {
                let values = rows
                    .iter()
                    .filter(|r| r.n == largest)
                    .map(|r| r.value(name));
                let (cpu, wall) = values.unzip();
                (median(cpu), median(wall))
            };
            let (block_path, block_wall) = at("block_path");
            let (execute, execute_wall) = at("execute");
            let budget_execute = self.options.profile.execution_budget_ms(largest);
            let ceiling = largest as f64 / (block_path / 1e3);
            let with_budget = largest as f64 / ((block_path - execute + budget_execute) / 1e3);
            let (v, _) = at("V_build_to_certificate");
            let (d, _) = at("D_post_certificate");
            println!(
                "[{}] n={largest}: median execute wall {execute_wall:.1} ms ({:.1} us/transfer), \
                 estimated block_path wall {block_wall:.1} ms, signed cadence {} ms",
                workload.label(),
                execute_wall * 1e3 / largest as f64,
                self.options.profile.cadence_ms,
            );
            println!(
                "[{}] n={largest}: block_path CPU {block_path:.1} ms -> serial ceiling {ceiling:.0} transfers/s; \
                 assuming execute CPU of {budget_execute:.1} ms, {with_budget:.0} transfers/s; \
                 V={v:.1} ms D={d:.1} ms CPU (one validator, no network hops)",
                workload.label()
            );
            let mut ceilings = Map::new();
            ceilings.insert("n".into(), Value::from(largest));
            ceilings.insert("block_path_cpu_ms".into(), Value::from(block_path));
            ceilings.insert("assumed_execute_cpu_ms".into(), Value::from(budget_execute));
            ceilings.insert("serial_ceiling_tps".into(), Value::from(ceiling));
            ceilings.insert(
                "serial_ceiling_tps_execute_at_budget".into(),
                Value::from(with_budget),
            );
            ceilings.insert("V_cpu_ms".into(), Value::from(v));
            ceilings.insert("D_cpu_ms".into(), Value::from(d));
            let mut w = Map::new();
            w.insert("phases".into(), Value::Object(phases));
            w.insert("ceiling".into(), Value::Object(ceilings));
            by_workload.insert(workload.label().to_owned(), Value::Object(w));
        }
        summary.insert("workloads".into(), Value::Object(by_workload));
        summary.insert("load1_end".into(), Value::from(clocks::load_average()[0]));
        summary.insert(
            "swap_used_mib_end".into(),
            Value::from(clocks::swap_used_mib()),
        );
        summary.insert(
            "memory_free_percent_end".into(),
            Value::from(clocks::memory_free_percent()),
        );
        let paging = measured
            .iter()
            .filter(|r| r.faults().0 >= MAJOR_FAULT_FLAG)
            .count();
        summary.insert("paging_blocks".into(), Value::from(paging));
        println!(
            "measured blocks with >= {MAJOR_FAULT_FLAG} major faults (PAGING): {paging} of {}",
            measured.len()
        );
        self.write_json(&Value::Object(summary));
    }
}

/// Count the complete canonical singleton response from the already checked receipt.
/// Use the committed epoch's original voter keys and proofs, as Core's proof reader does.
/// This sizing pass runs after timing and supplies no additional finality authority.
fn finality_response_bytes(
    committed: &iroha_core::sumeragi::certified_chain::CommittedBlock,
    wire: Vec<u8>,
) -> usize {
    use iroha_data_model::sumeragi_finality::{FinalityValidator, SumeragiFinalityProof};

    let proof = SumeragiFinalityProof {
        block_header: committed.block().header(),
        block_wire: wire,
        committee: committed
            .commitment()
            .schedule
            .current
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect(),
    };
    norito::canonical_frame_len(&proof).expect("canonical finality response length")
}

/// Ordinary least squares `y = a + b x`; returns `(a, b)`.
fn fit(points: &[(f64, f64)]) -> (f64, f64) {
    let n = points.len() as f64;
    if points.len() < 2 {
        return (f64::NAN, f64::NAN);
    }
    let mean_x = points.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_y = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mean_x).powi(2)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mean_x) * (p.1 - mean_y)).sum();
    if sxx == 0.0 {
        // With just one block size (e.g. --one-second), neither parameter is identifiable.
        return (f64::NAN, f64::NAN);
    }
    let slope = sxy / sxx;
    (slope.mul_add(-mean_x, mean_y), slope)
}

fn run(options: Options) {
    let load = clocks::load_average();
    println!(
        "bench=transfer_pipeline schema={SCHEMA} profile={} cpu_clocks={} host_cpus={} load={:.1}/{:.1}/{:.1} swap_used_mib={:.0} memory_free_pct={:.0}",
        if cfg!(debug_assertions) {
            "DEBUG(not comparable; build with --release)"
        } else {
            "release"
        },
        clocks::available(),
        std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get),
        load[0],
        load[1],
        load[2],
        clocks::swap_used_mib(),
        clocks::memory_free_percent()
    );
    println!(
        "shape: {} payers, workloads={}, sizes={:?}, reps={}, warmup={}; genesis max {} inputs, {} ms cadence, \
         fee 1 unit of the canonical fee asset per transfer, burned; principal nativepayment/principal; \
         one in-process validator (CertifiedTestChain: production assembler, RS16 authoring, StateExecutor, Kura, publication; \
         fixture signs the 3 Commit votes)",
        options.payers,
        options
            .workloads
            .iter()
            .map(|w| w.label())
            .collect::<Vec<_>>()
            .join(","),
        options.sizes,
        options.reps,
        options.warmup_size,
        options.profile.max_inputs,
        options.profile.cadence_ms,
    );
    let setup = Instant::now();
    let mut bench = Bench::start(options);
    println!(
        "setup_s={:.1} genesis_height={} mark_overhead_us={:.1}",
        setup.elapsed().as_secs_f64(),
        bench.chain.height(),
        bench.mark_overhead_us
    );
    let workloads = bench.options.workloads.clone();
    let sizes = bench.options.sizes.clone();
    if bench.options.warmup_size > 0 {
        for &workload in &workloads {
            let n = bench.options.warmup_size;
            bench.run_block(workload, n, 0, false);
        }
    }
    for rep in 0..bench.options.reps {
        for &n in &sizes {
            for &workload in &workloads {
                bench.run_block(workload, n, rep, true);
            }
        }
    }
    bench.summary();
}

fn main() {
    let options = parse_options(std::env::args().skip(1));
    // Deep Norito and State recursion needs more than the default main-thread stack.
    std::thread::Builder::new()
        .name("transfer-bench".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(move || run(options))
        .expect("benchmark thread")
        .join()
        .expect("benchmark failed");
}

#[cfg(test)]
mod tests {
    //! Run with `cargo test --release -p integration_tests --example transfer_pipeline_bench`.
    use super::*;

    fn args(list: &[&str]) -> Options {
        parse_options(list.iter().map(|s| (*s).to_owned()))
    }

    fn on_big_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    fn sample(cpu: f64, wall: f64) -> PhaseSample {
        PhaseSample {
            wall_ms: wall,
            process_cpu_ms: cpu,
            ..PhaseSample::default()
        }
    }

    #[test]
    fn parse_options_defaults_and_overrides() {
        let defaults = args(&[]);
        assert_eq!(defaults.profile, DEFAULT_PROFILE);
        assert_eq!(defaults.sample_size, 2048);
        assert_eq!(defaults.sizes, vec![1, 64, 512, 2048]);
        assert_eq!(
            defaults.workloads,
            vec![Workload::Disjoint, Workload::Shared]
        );
        assert_eq!(defaults.payers, DEFAULT_PAYERS);
        assert!(defaults.threads && defaults.sample_dir.is_none());
        assert_eq!(defaults.early_body, EarlyBody::On);
        assert_eq!(defaults.history_bytes, 0);
        let custom = args(&[
            "--sizes",
            "2,4",
            "--workloads",
            "shared",
            "--reps",
            "5",
            "--warmup",
            "0",
            "--payers",
            "8",
            "--label",
            "x",
            "--no-threads",
            "--sample-dir",
            "/s",
            "--sample-phases",
            "execute",
            "--sample-size",
            "4",
            "--sample-interval-ms",
            "20",
            "--settle-max-ms",
            "7",
            "--early-body",
            "alternate",
            "--history-bytes",
            "4096",
        ]);
        let modes = [EarlyBody::On, EarlyBody::Off, custom.early_body];
        assert_eq!(
            modes.map(|mode| [0, 1, 2, 3, 4].map(|rep| mode.writes(rep))),
            [[true; 5], [false; 5], [true, false, false, true, true]]
        );
        assert_eq!(custom.history_bytes, 4096);
        assert_eq!(custom.sizes, vec![2, 4]);
        assert_eq!(custom.workloads, vec![Workload::Shared]);
        assert_eq!((custom.reps, custom.warmup_size, custom.payers), (5, 0, 8));
        assert_eq!(custom.label, "x");
        assert!(!custom.threads);
        assert_eq!(custom.sample_phases, vec!["execute".to_owned()]);
        assert_eq!(
            (
                custom.sample_size,
                custom.sample_interval_ms,
                custom.settle_max_ms
            ),
            (4, 20, 7)
        );
    }

    #[test]
    fn one_second_defaults_to_one_full_block_size_and_accepts_smaller_samples() {
        let full = args(&["--one-second"]);
        assert_eq!(full.sizes, vec![20_000]);
        assert_eq!(full.sample_size, 20_000);
        assert_eq!(full.profile.execution_budget_ms(20_000), 500.0);
        assert_eq!(DEFAULT_PROFILE.execution_budget_ms(2_048), 102.4);
        for kind in ["block", "summary"] {
            let header = full.json_header(kind);
            assert_eq!(header["kind"], Value::from(kind));
            assert_eq!(header["max_inputs"], Value::from(20_000_u32));
            assert_eq!(header["cadence_ms"], Value::from(1_000_u64));
        }
        for flags in [
            [
                "--one-second",
                "--sizes",
                "4096,20000",
                "--sample-size",
                "4096",
            ],
            [
                "--sizes",
                "4096,20000",
                "--sample-size",
                "4096",
                "--one-second",
            ],
        ] {
            let custom = args(&flags);
            assert_eq!(custom.sizes, vec![4096, 20_000]);
            assert_eq!(custom.sample_size, 4096);
        }
    }

    #[test]
    fn one_second_rejects_out_of_range_sizes() {
        for flag in ["--sizes", "--warmup", "--sample-size"] {
            assert!(std::panic::catch_unwind(|| args(&["--one-second", flag, "20001"])).is_err());
        }
        assert!(std::panic::catch_unwind(|| args(&["--one-second", "--sizes", "0"])).is_err());
    }

    #[test]
    #[should_panic(expected = "limited to the signed")]
    fn parse_options_rejects_blocks_above_the_signed_limit() {
        let _ = args(&["--sizes", "4096"]);
    }

    #[test]
    fn workload_labels_are_stable() {
        assert_eq!(Workload::Disjoint.label(), "disjoint");
        assert_eq!(Workload::Shared.label(), "shared");
        assert_eq!(Workload::Mixed.label(), "mixed");
    }

    #[test]
    fn workload_payments_are_stable_and_mixed_ones_vary() {
        assert_eq!(Workload::Disjoint.payment(130, 128), (2, 2, 1));
        assert_eq!(Workload::Shared.payment(130, 128), (2, 0, 1));
        let mixed: Vec<_> = (0..20_000)
            .map(|serial| Workload::Mixed.payment(serial, 128))
            .collect();
        assert!(mixed.iter().all(|&(payer, payee, amount)| {
            payer < 128 && payee < 128 && (1..=5_000).contains(&amount)
        }));
        let distinct = |values: Vec<u64>| {
            values
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        };
        assert_eq!(distinct(mixed.iter().map(|p| p.0 as u64).collect()), 128);
        assert_eq!(distinct(mixed.iter().map(|p| p.1 as u64).collect()), 128);
        assert!(distinct(mixed.iter().map(|p| p.2).collect()) > 4_000);
    }

    #[test]
    fn ms_converts_nanoseconds() {
        assert!((ms(1_500_000) - 1.5).abs() < 1e-12);
    }

    #[test]
    fn fit_recovers_a_line() {
        let (a, b) = fit(&[(1.0, 3.0), (2.0, 5.0), (4.0, 9.0)]);
        assert!((a - 1.0).abs() < 1e-9 && (b - 2.0).abs() < 1e-9);
        assert!(fit(&[(1.0, 1.0)]).0.is_nan());
        let (fixed, slope) = fit(&[(2.0, 1.0), (2.0, 3.0)]);
        assert!(fixed.is_nan() && slope.is_nan());
    }

    #[test]
    fn phase_json_keeps_every_worker_alongside_state() {
        let mut phase = PhaseSample::default();
        assert_eq!(phase.thread_groups_json(), Value::Array(Vec::new()));
        phase.by_name.push(("sumeragi-state-exec".into(), 10.0, 1));
        for i in 0..8 {
            phase
                .by_name
                .push((format!("pipeline-worker-{i}"), f64::from(8 - i), 1));
        }
        let Value::Array(groups) = phase.thread_groups_json() else {
            panic!("expected a thread array");
        };
        assert_eq!(groups.len(), 9);
        assert_eq!(
            groups[8],
            Value::Array(vec![
                Value::from("pipeline-worker-7"),
                Value::from(1.0),
                Value::from(1_usize),
            ])
        );
    }

    #[test]
    fn phase_subtracts_clocks_and_groups_threads_by_name() {
        let start = Instant::now();
        let thread = |id, name: &str, cpu_ns| ThreadCpu {
            id,
            name: name.to_owned(),
            cpu_ns,
            running: false,
        };
        let a = Mark {
            wall: start,
            thread_ns: 1_000_000,
            process_ns: 2_000_000,
            major_faults: 5,
            minor_faults: 10,
            threads: vec![thread(1, "w", 0), thread(2, "w", 1_000_000)],
        };
        let b = Mark {
            wall: start + Duration::from_millis(3),
            thread_ns: 2_000_000,
            process_ns: 6_000_000,
            major_faults: 7,
            minor_faults: 30,
            threads: vec![
                thread(1, "w", 1_000_000),
                thread(2, "w", 3_000_000),
                thread(3, "new", 500_000),
            ],
        };
        let p = phase(&a, &b);
        assert!((p.wall_ms - 3.0).abs() < 1e-9);
        assert!((p.thread_cpu_ms - 1.0).abs() < 1e-9);
        assert!((p.process_cpu_ms - 4.0).abs() < 1e-9);
        assert!((p.max_thread_cpu_ms - 2.0).abs() < 1e-9);
        assert_eq!(p.max_thread, "w");
        assert_eq!(p.by_name[0].0, "w");
        assert!((p.by_name[0].1 - 3.0).abs() < 1e-9);
        assert_eq!(p.by_name[0].2, 2);
        assert_eq!(p.by_name[1].0, "new");
        assert_eq!((p.major_faults, p.minor_faults), (2, 20));
    }

    #[test]
    fn mark_reads_monotonic_clocks() {
        let a = mark(true);
        let mut x = 0_u64;
        for i in 0..200_000_u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        std::hint::black_box(x);
        let b = mark(true);
        assert!(b.wall >= a.wall);
        assert!(b.thread_ns >= a.thread_ns && b.process_ns >= a.process_ns);
        if clocks::available() {
            assert!(b.process_ns > 0);
            assert!(!b.threads.is_empty());
        }
    }

    #[test]
    fn clocks_report_the_calling_thread_and_host() {
        let threads = clocks::threads();
        if clocks::available() {
            let me = clocks::current_thread_id();
            assert!(threads.iter().any(|t| t.id == me && t.running));
            assert!(clocks::load_average()[0] >= 0.0);
            assert!(clocks::max_rss_bytes() > 0);
            assert!(clocks::thread_ns() <= clocks::process_ns());
            let (major, minor) = clocks::faults();
            assert!(minor > 0 && major <= major + minor);
            assert!(clocks::swap_used_mib() >= 0.0);
            let free = clocks::memory_free_percent();
            assert!((0.0..=100.0).contains(&free));
        }
    }

    #[test]
    fn settle_returns_when_other_threads_are_idle() {
        let started = Instant::now();
        let _ = settle(200);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn sampler_writes_a_report_when_sample_is_available() {
        if !std::path::Path::new("/usr/bin/sample").exists() {
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("transfer-bench-sample-{}", std::process::id()));
        if let Some(sampler) = start_sampler(&dir, "probe", 10) {
            std::thread::sleep(Duration::from_millis(50));
            let path = stop_sampler(sampler);
            assert!(path.exists(), "sample report {path:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sampler_stops_when_the_phase_ends_as_soon_as_it_attaches() {
        if !std::path::Path::new("/usr/bin/sample").exists() {
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("transfer-bench-sample-race-{}", std::process::id()));
        let started = Instant::now();
        if let Some(sampler) = start_sampler(&dir, "race", 2) {
            // The first stop request can arrive before the sampler is ready.
            let path = stop_sampler(sampler);
            assert!(path.exists(), "sample report {path:?}");
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "the sampler stalled during attachment or ran on after the phase ended"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sampler_interrupt_during_startup_does_not_imply_completion() {
        assert!(!sampling_completed(" [Interrupted]\n"));
        assert!(sampling_completed(
            "Sampling completed, processing symbols...\n"
        ));
        assert!(!sampling_completed(
            "Sampling process 1 for 3600 seconds with 2 milliseconds of run time between samples\n"
        ));
        assert!(!sampling_completed(
            "Sample analysis of process 1 written to file /tmp/x.txt\n"
        ));
    }

    #[test]
    fn block_record_derives_v_d_and_block_path() {
        let phases = PHASES
            .iter()
            .enumerate()
            .map(|(i, name)| (*name, sample((i + 1) as f64, 10.0 * (i + 1) as f64)))
            .collect();
        let mut record = BlockRecord {
            workload: Workload::Disjoint,
            n: 1,
            rep: 0,
            measured: true,
            early_body: false,
            phases,
        };
        // qc_probe=1 admission=2 assemble=3 availability=4 execute=5 prepare=6 append=7
        // prepare_repeat=8 publish=9 async_tail=10 readback=11 publish_ack=12
        assert_eq!(record.value("prepare_net").0, 5.0);
        assert_eq!(record.value("publish_worker"), (12.0, 120.0));
        assert_eq!(record.value("V_build_to_certificate").0, 13.0);
        assert_eq!(
            record.value("D_post_certificate").0,
            5.0 + 7.0 + 12.0 + 10.0
        );
        assert_eq!(record.value("block_path").0, 47.0);
        assert_eq!(record.value("admission_plus_block_path").0, 49.0);
        assert_eq!(record.value("execute"), (5.0, 50.0));
        assert_eq!(record.get("append").process_cpu_ms, 7.0);
        for (_, phase) in &mut record.phases {
            phase.major_faults = 1;
            phase.minor_faults = 2;
        }
        assert_eq!(record.faults(), (11, 22));
    }

    #[test]
    fn fixture_identities_are_deterministic_and_distinct() {
        let first = pairs(3);
        let again = pairs(3);
        assert_eq!(first.len(), 3);
        for (a, b) in first.iter().zip(&again) {
            assert_eq!(a.payer, b.payer);
            assert_eq!(a.payee, b.payee);
            assert_ne!(a.payer, a.payee);
        }
        assert_ne!(first[0].payer, first[1].payer);
        assert_eq!(fee_sink(), fee_sink());
        assert_ne!(principal(), fee_asset());
    }

    #[test]
    fn genesis_config_carries_limits_fees_and_funding() {
        let config = genesis_config(&pairs(2), DEFAULT_PROFILE);
        assert_eq!(config.genesis_block_cadence_ms.get(), 100);
        // Four registrations, then three mints per pair: payers and payees are created by
        // receipt under the signed admission quota, never registered explicitly.
        assert_eq!(config.genesis_instructions.len(), 4 + 3 * 2);
        let admission = config
            .genesis_parameters
            .iter()
            .find_map(|parameter| match parameter {
                Parameter::Custom(custom) => AccountAdmissionPolicy::from_custom_parameter(custom),
                _ => None,
            })
            .expect("signed account-admission quota");
        assert_eq!(admission.max_implicit_creations_per_tx(), 4);
        assert!(
            config
                .genesis_parameters
                .iter()
                .any(|p| matches!(p, Parameter::Custom(_)))
        );
        assert!(
            config
                .genesis_parameters
                .iter()
                .any(|p| matches!(p, Parameter::Block(_)))
        );
    }

    #[test]
    fn one_second_commits_the_full_capacity_and_uses_its_cadence_for_small_blocks() {
        on_big_stack(|| {
            let mut bench = Bench::start(args(&[
                "--one-second",
                "--payers",
                "2",
                "--sizes",
                "3",
                "--warmup",
                "0",
            ]));
            let height = bench.chain.height();
            let parent = bench
                .chain
                .committed(height)
                .block()
                .header()
                .creation_time();
            bench.run_block(Workload::Shared, 3, 0, true);
            let block = bench.chain.committed(height + 1);
            assert_eq!(
                block.block().header().creation_time(),
                parent + Duration::from_secs(1)
            );
            assert_eq!(block.block().network_entrypoint_count(), 3);
            let view = bench.chain.state().view();
            let proof = iroha_core::sumeragi::finality::build_proof(&view, height + 1).unwrap();
            let encoded = norito::encode_canonical(&proof).unwrap();
            assert!(encoded.len() > proof.block_wire.len());
            assert_eq!(
                finality_response_bytes(&block, block.block().encode_wire().unwrap()),
                encoded.len()
            );
            let limits = view.world().parameters().block();
            assert_eq!(limits.max_transactions().get(), 20_000);
            assert_eq!(
                limits
                    .fastpq_source()
                    .maximum_network_inputs(limits.execution_output())
                    .unwrap(),
                20_000
            );
        });
    }

    #[test]
    fn end_to_end_blocks_verify_and_summarize() {
        on_big_stack(|| {
            let mut options = args(&[
                "--sizes",
                "1,3",
                "--reps",
                "1",
                "--warmup",
                "0",
                "--payers",
                "2",
                "--settle-max-ms",
                "200",
            ]);
            options.label = "unit".into();
            let mut bench = Bench::start(options);
            assert!(!bench.sampled(3, true, "execute"));
            let genesis_height = bench.chain.height();
            for workload in [Workload::Disjoint, Workload::Shared] {
                for n in [1, 3] {
                    bench.run_block(workload, n, 0, true);
                }
            }
            assert_eq!(bench.records.len(), 4);
            assert_eq!(bench.chain.height(), genesis_height + 4);
            let payee = AssetId::of(principal(), bench.pairs[0].payee.clone());
            // Shared blocks pay pair 0's recipient 4 times, disjoint ones twice (1 + 2 of 3).
            assert_eq!(bench.ledger.balances[&payee], Quantity::from(1_u32 + 2 + 4));
            for record in &bench.records {
                assert!(record.get("execute").wall_ms > 0.0);
            }
            bench.summary();
        });
    }
}
