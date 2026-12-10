//! Emit pacemaker vectors (spec §9, and the §2.1 load sample and run) from the stock Rust
//! `iroha_sumeragi::pacemaker`.
//!
//! Every line is `<op> <args…> = <expected…>`. The Makoto checker replays the arguments
//! and must print exactly the expected text. The arguments are decimal `u64` values; `none`
//! is an absent value.
//!
//! - `load_sample <now> <anchor> <work> <accepted> = <0|1|none>`: `pacemaker::load_sample`.
//! - `run <run> <height> <view> <loaded> = <run>`: `pacemaker::extend_run`, a run written
//!   `<height>:<since>:<last>` or `none`.
//! - `run_since <run> <height> <w> = <since|none>`: `pacemaker::run_since` (clamped to the
//!   64-view load window).
//! - `validate_local <13 local words> …`: the local words end with `load_delay`, and the
//!   load-attestation timing rule prints `LoadAttestationTiming <t_base> <needed>`.
//!
//! Usage: `makoto_pacemaker_vectors <seed> <cases> > vectors.txt`.

use std::{env, fmt::Write as _};

use iroha_sumeragi::{
    api::{ConfigError, LocalParams},
    availability::recommended_data_availability_layout,
    pacemaker::{
        self, FRAME_OVERHEAD, MAX_VIEW_TIMEOUT, Pacemaker, StartChange, anchor, ceil_log2,
        effective_t_max, ewma, exec_retry_delay, extend_run, level_cap, load_sample,
        minimum_transport_frame_bytes, propose_allowance, retransmit_spacing, run_since,
        t_req_nominal, validate_chain, validate_local, view_timeout,
    },
    types::{ChainParams, Committee, EpochConfig, EpochId, Hash32, HeightConfig, PublicKey},
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 { 0 } else { self.next() % bound }
    }

    /// A value from a mixture that favours small numbers, the §9.3 defaults and boundaries.
    fn word(&mut self) -> u64 {
        const EDGES: [u64; 16] = [
            0,
            1,
            2,
            3,
            50,
            250,
            500,
            1_000,
            2_000,
            3_000,
            30_000,
            MAX_VIEW_TIMEOUT - 1,
            MAX_VIEW_TIMEOUT,
            MAX_VIEW_TIMEOUT + 1,
            u64::MAX - 1,
            u64::MAX,
        ];
        match self.below(8) {
            0 => EDGES[usize::try_from(self.below(16)).unwrap()],
            1 => self.below(16),
            2 => self.below(5_000),
            3 => self.below(100_000),
            4 => 1u64 << self.below(64),
            5 => (1u64 << self.below(64))
                .wrapping_add(self.below(3))
                .wrapping_sub(1),
            6 => self.below(1u64 << 41),
            _ => self.next(),
        }
    }

    fn word32(&mut self) -> u32 {
        match self.below(4) {
            0 => u32::try_from(self.below(10)).unwrap(),
            1 => u32::try_from(self.below(200)).unwrap(),
            2 => u32::MAX - u32::try_from(self.below(3)).unwrap(),
            _ => u32::try_from(self.next() >> 32).unwrap(),
        }
    }

    fn option(&mut self) -> Option<u64> {
        if self.below(3) == 0 {
            None
        } else {
            Some(self.word())
        }
    }
}

fn local_words(local: &LocalParams) -> String {
    format!(
        "{} {} {} {} {} {} {} {} {} {} {} {} {}",
        local.t_base,
        local.t_max,
        local.start_cap,
        local.decay_after,
        local.rebroadcast_interval,
        local.status_keepalive,
        local.build_timeout,
        local.fetch_retry,
        local.sync_batch,
        local.sync_retry,
        local.sync_max_bytes,
        local.max_observers,
        local.load_delay
    )
}

fn chain_words(chain: &ChainParams) -> String {
    format!(
        "{} {} {} {} {} {}",
        chain.block_time,
        chain.payload_retry_interval,
        chain.e_max,
        chain.a_max,
        chain.max_block_bytes,
        chain.epoch_length
    )
}

fn option_words(value: Option<u64>) -> String {
    value.map_or_else(|| "0 0".to_owned(), |v| format!("1 {v}"))
}

fn run_text(run: Option<(u64, u64, u64)>) -> String {
    run.map_or_else(
        || "none".to_owned(),
        |(h, since, last)| format!("{h}:{since}:{last}"),
    )
}

/// A run near `(height, view)`: absent, ending just before, at or after `view`, at another
/// height, or anywhere. `at` biases the run's last view towards `view` (`run_since`) instead of
/// `view − 1` (`run`).
fn random_run(rng: &mut Rng, height: u64, view: u64, at: bool) -> Option<(u64, u64, u64)> {
    let last = match (rng.below(6), at) {
        (0, _) => return None,
        (1 | 2, false) | (1, true) => view.wrapping_sub(1),
        (3, _) | (2, true) => view,
        (4, _) => view.wrapping_sub(2 + rng.below(3)),
        _ => rng.word(),
    };
    let h = if rng.below(5) == 0 {
        height.wrapping_add(1 + rng.below(2))
    } else {
        height
    };
    Some((h, last - rng.below(last.min(20) + 1), last))
}

fn option_text(value: Option<u64>) -> String {
    value.map_or_else(|| "none".to_owned(), |v| v.to_string())
}

fn config(n: usize, params: ChainParams) -> HeightConfig {
    let keys = (0..n)
        .map(|i| {
            let mut raw = vec![0u8; 48];
            raw[..8].copy_from_slice(&u64::try_from(i).unwrap().to_be_bytes());
            PublicKey::new(raw).unwrap()
        })
        .collect();
    HeightConfig {
        epoch: Box::new(EpochConfig {
            da_layout: recommended_data_availability_layout(),
            id: EpochId {
                epoch: 0,
                context: Hash32([0xE0; 32]),
            },
            authority_generation: Hash32([0xE1; 32]),
            first_height: 0,
            last_height: u64::MAX,
            leader_seed: Hash32([0xE2; 32]),
        }),
        committee: Committee::new(keys).unwrap(),
        params,
    }
}

fn error_text(error: ConfigError) -> String {
    match error {
        ConfigError::TMaxBelowRequirement { t_max, t_req } => {
            format!("TMaxBelowRequirement {t_max} {t_req}")
        }
        ConfigError::ZeroInterval(name) => format!("ZeroInterval {name}"),
        ConfigError::LoadAttestationTiming { t_base, needed } => {
            format!("LoadAttestationTiming {t_base} {needed}")
        }
        other => format!("{other:?}"),
    }
}

fn verdict(outcome: Result<(), ConfigError>) -> String {
    outcome.map_or_else(error_text, |()| "ok".to_owned())
}

fn change_text(change: StartChange) -> &'static str {
    match change {
        StartChange::Raised => "Raised",
        StartChange::Decayed => "Decayed",
        StartChange::Unchanged => "Unchanged",
    }
}

fn random_chain(rng: &mut Rng) -> ChainParams {
    let mut chain = ChainParams::default();
    match rng.below(4) {
        0 => {}
        1 => {
            chain.e_max = rng.below(30_000);
            chain.a_max = rng.below(10_000);
            chain.max_block_bytes = u32::try_from(rng.below(1 << 26)).unwrap();
        }
        2 => {
            chain.block_time = rng.word();
            chain.payload_retry_interval = rng.word();
            chain.e_max = rng.word();
            chain.a_max = rng.word();
            chain.max_block_bytes = rng.word32();
        }
        _ => {
            chain.e_max = 4_000 + rng.below(20_000);
            chain.max_block_bytes = (16 * 1024 * 1024 - 1) + u32::try_from(rng.below(3)).unwrap();
        }
    }
    chain
}

/// Defaults for `n` with zero to three fields moved, often to a boundary of a §9.4 rule.
fn random_local(rng: &mut Rng, n: usize) -> LocalParams {
    let mut local = LocalParams::for_committee_size(n);
    for _ in 0..rng.below(4) {
        match rng.below(14) {
            0 => local.t_base = rng.word(),
            1 => {
                local.t_max = local
                    .t_max
                    .wrapping_add(rng.below(40_000))
                    .wrapping_sub(20_000)
            }
            2 => local.start_cap = rng.word32(),
            3 => local.decay_after = rng.word32(),
            4 => {
                local.rebroadcast_interval = (local.t_base / 2)
                    .wrapping_add(rng.below(3))
                    .wrapping_sub(1)
            }
            5 => local.status_keepalive = rng.below(3),
            6 => local.build_timeout = rng.below(3),
            7 => {
                local.fetch_retry = local
                    .rebroadcast_interval
                    .wrapping_add(rng.below(3))
                    .wrapping_sub(1)
            }
            8 => {
                local.sync_batch =
                    [0, 1, 1024, 1025, u16::MAX][usize::try_from(rng.below(5)).unwrap()]
            }
            9 => local.sync_retry = rng.below(3),
            10 => {
                local.sync_max_bytes =
                    (16 * 1024 * 1024 + FRAME_OVERHEAD - 1) + u32::try_from(rng.below(3)).unwrap()
            }
            11 => local.rebroadcast_interval = rng.word(),
            // Around the load-attestation timing bound `build_timeout + 6·load_delay < T_base`.
            12 => {
                local.load_delay = match rng.below(3) {
                    0 => rng.word(),
                    _ => (local.t_base.saturating_sub(local.build_timeout) / 6)
                        .wrapping_add(rng.below(3))
                        .wrapping_sub(1),
                }
            }
            _ => local.fetch_retry = rng.word(),
        }
    }
    local
}

fn seats(rng: &mut Rng) -> usize {
    [1, 4, 7, 9, 10, 22, 31, 100, 1024][usize::try_from(rng.below(9)).unwrap()]
}

fn free_functions(rng: &mut Rng, out: &mut String, cases: usize) {
    // §9.3 tables, the Rust unit-test edges and every level up to the 128-term limit.
    for (base, max) in [
        (2_000, 30_000),
        (3_000, 30_000),
        (2_000, 48_100),
        (1, MAX_VIEW_TIMEOUT),
        (1, u64::MAX),
        (0, 30_000),
        (0, 0),
        (7, MAX_VIEW_TIMEOUT),
        (u64::MAX, u64::MAX),
        (u64::MAX / 3, u64::MAX),
        (2_000, 2_000),
        (2_000, 2_001),
    ] {
        writeln!(out, "level_cap {base} {max} = {}", level_cap(base, max)).unwrap();
        for level in (0..=132).chain([u32::MAX - 1, u32::MAX]) {
            writeln!(
                out,
                "view_timeout {base} {max} {level} = {}",
                view_timeout(base, max, level)
            )
            .unwrap();
        }
    }
    for x in (0..70).chain([u64::MAX - 1, u64::MAX, 1 << 63, (1 << 63) + 1]) {
        writeln!(out, "ceil_log2 {x} = {}", ceil_log2(x)).unwrap();
    }
    for _ in 0..cases {
        let (base, max) = (rng.word(), rng.word());
        let level = rng.word32();
        writeln!(
            out,
            "view_timeout {base} {max} {level} = {}",
            view_timeout(base, max, level)
        )
        .unwrap();
        let level = u32::try_from(rng.below(140)).unwrap();
        writeln!(
            out,
            "view_timeout {base} {max} {level} = {}",
            view_timeout(base, max, level)
        )
        .unwrap();
        writeln!(out, "level_cap {base} {max} = {}", level_cap(base, max)).unwrap();
        let word = rng.word();
        writeln!(out, "ceil_log2 {word} = {}", ceil_log2(word)).unwrap();
        let n = seats(rng);
        let local = random_local(rng, n);
        let chain = random_chain(rng);
        writeln!(
            out,
            "t_req_nominal {} {} {n} = {}",
            local_words(&local),
            chain_words(&chain),
            t_req_nominal(&local, &chain, n)
        )
        .unwrap();
        writeln!(
            out,
            "effective_t_max {} {} {n} = {}",
            local_words(&local),
            chain_words(&chain),
            effective_t_max(&local, &config(n, chain))
        )
        .unwrap();
        let count = usize::try_from(rng.below(4)).unwrap();
        let configs = (0..count)
            .map(|_| {
                let n = seats(rng);
                (n, random_chain(rng))
            })
            .collect::<Vec<_>>();
        let heights = configs
            .iter()
            .map(|(n, chain)| config(*n, *chain))
            .collect::<Vec<_>>();
        let borrowed = heights.iter().collect::<Vec<_>>();
        let mut line = format!("validate_local {} {count}", local_words(&local));
        for (n, chain) in &configs {
            write!(line, " {} {n}", chain_words(chain)).unwrap();
        }
        writeln!(
            out,
            "{line} = {}",
            verdict(validate_local(&local, &borrowed))
        )
        .unwrap();
        let limit = match rng.below(3) {
            0 => minimum_transport_frame_bytes(chain.max_block_bytes)
                .wrapping_add(rng.below(3))
                .wrapping_sub(1),
            _ => rng.word(),
        };
        writeln!(
            out,
            "validate_chain {} {limit} = {}",
            chain_words(&chain),
            verdict(validate_chain(&chain, limit))
        )
        .unwrap();
        let (view, build) = (rng.word(), rng.word());
        writeln!(
            out,
            "propose_allowance {view} {} {build} = {}",
            chain_words(&chain),
            propose_allowance(view, &chain, build)
        )
        .unwrap();
        let view = if rng.below(2) == 0 { 0 } else { view };
        let (enter, prop) = (rng.word(), rng.option());
        writeln!(
            out,
            "anchor {enter} {view} {} {} {build} = {}",
            option_words(prop),
            chain_words(&chain),
            anchor(enter, view, prop, &chain, build)
        )
        .unwrap();
        // The §2.1 load sample at, just before or just after the anchor, or at any time.
        let at = anchor(enter, view, prop, &chain, build);
        let now = match rng.below(4) {
            0 => at.saturating_sub(1),
            1 => at,
            2 => at.saturating_add(1),
            _ => rng.word(),
        };
        let (work, accepted) = (rng.below(2) == 1, rng.below(2) == 1);
        writeln!(
            out,
            "load_sample {now} {at} {} {} = {}",
            u64::from(work),
            u64::from(accepted),
            option_text(load_sample(now, at, work, accepted).map(u64::from))
        )
        .unwrap();
        // The §2.1 run: extension at the next anchor, and the attested start of a timeout.
        let height = if rng.below(4) == 0 {
            rng.word()
        } else {
            1 + rng.below(100)
        };
        let view = if rng.below(4) == 0 {
            rng.word()
        } else {
            rng.below(40)
        };
        let run = random_run(rng, height, view, false);
        let loaded = rng.below(3) > 0;
        writeln!(
            out,
            "run {} {height} {view} {} = {}",
            run_text(run),
            u64::from(loaded),
            run_text(extend_run(run, height, view, loaded))
        )
        .unwrap();
        let run = random_run(rng, height, view, true);
        writeln!(
            out,
            "run_since {} {height} {view} = {}",
            run_text(run),
            option_text(run_since(run, height, view))
        )
        .unwrap();
        let (a, b) = (rng.word(), rng.word());
        writeln!(out, "ewma {a} {b} = {}", ewma(a, b)).unwrap();
        let attempt = rng.word32();
        writeln!(
            out,
            "exec_retry_delay {attempt} {a} = {}",
            exec_retry_delay(attempt, a)
        )
        .unwrap();
        let k = rng.word32();
        writeln!(
            out,
            "retransmit_spacing {k} {a} {b} = {}",
            retransmit_spacing(k, a, b)
        )
        .unwrap();
        let bytes = rng.word32();
        writeln!(
            out,
            "minimum_transport_frame_bytes {bytes} = {}",
            minimum_transport_frame_bytes(bytes)
        )
        .unwrap();
    }
}

fn pacemaker_scenario(rng: &mut Rng, out: &mut String, steps: usize) {
    let n = seats(rng);
    let mut local = random_local(rng, n);
    if rng.below(3) == 0 {
        local.t_base = rng.word();
    }
    local.start_cap = [0, 1, 4, 7, u32::MAX][usize::try_from(rng.below(5)).unwrap()];
    local.decay_after = [0, 1, 3, 8, u32::MAX][usize::try_from(rng.below(5)).unwrap()];
    let t_max_eff = match rng.below(3) {
        0 => 30_000,
        1 => rng.word(),
        _ => local.t_base.saturating_mul(rng.below(40)),
    };
    let mut pm = Pacemaker::new(&local, t_max_eff);
    writeln!(
        out,
        "pm_new {} {t_max_eff} = {} {} {}",
        local_words(&local),
        pm.t_max_eff(),
        pm.level_cap(),
        pm.start_level()
    )
    .unwrap();
    for _ in 0..steps {
        let small_view = rng.below(12);
        let view = if rng.below(4) == 0 {
            rng.word()
        } else {
            small_view
        };
        match rng.below(16) {
            0 => {
                let value = rng.word();
                pm.set_t_max_eff(value);
                writeln!(
                    out,
                    "pm_set_t_max_eff {value} = {} {}",
                    pm.t_max_eff(),
                    pm.level_cap()
                )
                .unwrap();
            }
            1 => writeln!(out, "pm_level {view} = {}", pm.level(view)).unwrap(),
            2 => {
                let level = if rng.below(2) == 0 {
                    u32::try_from(small_view).unwrap()
                } else {
                    rng.word32()
                };
                writeln!(out, "pm_timeout_at {level} = {}", pm.timeout_at(level)).unwrap();
            }
            3 => writeln!(out, "pm_view_timeout {view} = {}", pm.view_timeout(view)).unwrap(),
            4 => {
                let at = rng.word();
                writeln!(
                    out,
                    "pm_view_deadline {at} {view} = {}",
                    pm.view_deadline(at, view)
                )
                .unwrap();
            }
            5 => writeln!(out, "pm_t_retx {view} = {}", pm.t_retx(view)).unwrap(),
            6 => {
                let (ready, pqc) = (rng.option(), rng.option());
                writeln!(
                    out,
                    "pm_stage1 {} {} {view} = {}",
                    option_words(ready),
                    option_words(pqc),
                    option_text(pm.stage1_deadline(ready, pqc, view))
                )
                .unwrap();
            }
            7 => {
                let (last, at) = (rng.option(), rng.word());
                writeln!(
                    out,
                    "pm_stage2 {} {at} {view} = {}",
                    option_words(last),
                    pm.stage2_deadline(last, at, view)
                )
                .unwrap();
            }
            8 => {
                let block_time = rng.word();
                writeln!(out, "pm_pace {block_time} = {}", pm.pace(block_time)).unwrap();
                let enter = rng.word();
                writeln!(
                    out,
                    "pm_propose_time {enter} {block_time} = {}",
                    pm.propose_time(enter, block_time)
                )
                .unwrap();
            }
            9 => {
                let e_max = rng.word();
                writeln!(out, "pm_exec_budget {e_max} = {}", pm.exec_budget(e_max)).unwrap();
            }
            10 => {
                let sample = rng.word();
                pm.record_commit_latency(sample);
                writeln!(
                    out,
                    "pm_record_commit_latency {sample} = {}",
                    pm.pace(u64::MAX)
                )
                .unwrap();
            }
            11 => {
                let sample = if rng.below(2) == 0 {
                    rng.below(2_000)
                } else {
                    rng.word()
                };
                pm.record_qc_latency(sample);
                writeln!(
                    out,
                    "pm_record_qc_latency {sample} = {}",
                    pm.t_retx(u64::MAX)
                )
                .unwrap();
            }
            12 => {
                let ms = if rng.below(2) == 0 {
                    rng.below(40_000)
                } else {
                    rng.word()
                };
                pm.record_exec(ms);
                writeln!(
                    out,
                    "pm_record_exec {ms} = {}",
                    option_text(pm.last_exec_ms())
                )
                .unwrap();
            }
            _ => {
                let commit_view = if rng.below(2) == 0 { 0 } else { view };
                let measured = match rng.below(4) {
                    0 => None,
                    1 => Some(rng.below(40_000)),
                    2 => Some(pm.timeout_at(pm.start_level()) / 2 + rng.below(3)),
                    _ => Some(rng.word()),
                };
                let change = pm.on_commit(commit_view, measured);
                writeln!(
                    out,
                    "pm_on_commit {commit_view} {} = {} {} {}",
                    option_words(measured),
                    change_text(change),
                    pm.start_level(),
                    pm.level(0)
                )
                .unwrap();
            }
        }
    }
}

fn main() {
    let mut args = env::args().skip(1);
    let seed = args.next().map_or(1, |s| s.parse().expect("seed"));
    let cases: usize = args.next().map_or(2_000, |s| s.parse().expect("cases"));
    let mut rng = Rng(seed);
    let mut out = String::new();
    // Every documented §9.4 rejection, plus the accepted defaults at each column.
    let defaults = LocalParams::default();
    for n in [1usize, 4, 7, 10, 22, 31] {
        let local = LocalParams::for_committee_size(n);
        let chain = ChainParams::default();
        let line = format!(
            "validate_local {} 1 {} {n}",
            local_words(&local),
            chain_words(&chain)
        );
        writeln!(
            out,
            "{line} = {}",
            verdict(validate_local(&local, &[&config(n, chain)]))
        )
        .unwrap();
    }
    writeln!(
        out,
        "validate_local {} 0 = {}",
        local_words(&defaults),
        verdict(validate_local(&defaults, &[]))
    )
    .unwrap();
    // The load-attestation timing (§2.1 (G2)) at its bound, with zero and saturating delays.
    for (t_base, build_timeout, load_delay) in [
        (2_000, 200, 299),
        (2_000, 200, 300),
        (1_701, 200, 250),
        (1_700, 200, 250),
        (3_000, 200, 466),
        (3_000, 200, 467),
        (2_000, 200, 0),
        (2_000, 200, u64::MAX),
        (2_000, u64::MAX, 0),
    ] {
        let local = LocalParams {
            t_base,
            rebroadcast_interval: t_base / 2,
            fetch_retry: t_base / 2,
            build_timeout,
            load_delay,
            ..defaults
        };
        writeln!(
            out,
            "validate_local {} 0 = {}",
            local_words(&local),
            verdict(validate_local(&local, &[]))
        )
        .unwrap();
    }
    // §9.4 chain rules at their boundaries, including the u32 FRAME_OVERHEAD headroom.
    let base = ChainParams::default();
    let limit = minimum_transport_frame_bytes(base.max_block_bytes);
    let edges = [
        (base, limit),
        (base, limit - 1),
        (
            ChainParams {
                block_time: 5_001,
                ..base
            },
            limit,
        ),
        (
            ChainParams {
                block_time: 5_000,
                ..base
            },
            limit,
        ),
        (
            ChainParams {
                block_time: 0,
                payload_retry_interval: 0,
                ..base
            },
            limit,
        ),
        (
            ChainParams {
                block_time: 1,
                payload_retry_interval: 0,
                ..base
            },
            limit,
        ),
        (
            ChainParams {
                max_block_bytes: u32::MAX - FRAME_OVERHEAD,
                ..base
            },
            u64::MAX,
        ),
        (
            ChainParams {
                max_block_bytes: u32::MAX - FRAME_OVERHEAD + 1,
                ..base
            },
            u64::MAX,
        ),
        (
            ChainParams {
                max_block_bytes: u32::MAX,
                ..base
            },
            u64::MAX,
        ),
    ];
    for (chain, limit) in edges {
        writeln!(
            out,
            "validate_chain {} {limit} = {}",
            chain_words(&chain),
            verdict(validate_chain(&chain, limit))
        )
        .unwrap();
    }
    free_functions(&mut rng, &mut out, cases);
    for _ in 0..cases / 10 {
        pacemaker_scenario(&mut rng, &mut out, 40);
    }
    // Sanity: the vectors exercise every validation outcome.
    for needle in [
        "= ok",
        "TMaxBelowRequirement",
        "RebroadcastTooLong",
        "SyncBatchZero",
        "SyncBatchTooLarge",
        "SyncMaxBytesTooSmall",
        "FetchRetryTooLong",
        "ZeroInterval t_base",
        "ZeroInterval rebroadcast_interval",
        "ZeroInterval status_keepalive",
        "ZeroInterval fetch_retry",
        "ZeroInterval sync_retry",
        "ZeroInterval build_timeout",
        "BlockTimeAbovePayloadRetry",
        "PayloadRetryIntervalZero",
        "MaxBlockBytesAboveTransport",
        "Raised",
        "Decayed",
        "Unchanged",
    ] {
        assert!(out.contains(needle), "no vector reaches {needle}");
    }
    let _ = pacemaker::PHI_NUM;
    print!("{out}");
}
