//! Shadow run: every approved relay epoch of a window, calculated twice, without any payout.
use super::reward_recompute::{exact_nanos, recompute};
use super::*;
use eyre::ensure;

/// Relay epochs one report may cover.
const MAX_SHADOW_EPOCHS: u64 = 1_000_000;

/// Calculate every approved relay epoch in a window and report what a payout would issue.
#[derive(clap::Args, Debug)]
pub struct IncentivesServiceShadowRunArgs {
    /// Independently obtained Parliament approval for the exact reward budget and routes.
    #[arg(long, value_name = "HEX")]
    pub approved_budget: String,
    /// Approved reward configuration. Its routes decide which relay epochs must be present.
    #[arg(long, value_name = "PATH")]
    pub config: PathBuf,
    /// First epoch of the window.
    #[arg(long, value_name = "EPOCH")]
    pub first_epoch: u32,
    /// Last epoch of the window (inclusive).
    #[arg(long, value_name = "EPOCH")]
    pub last_epoch: u32,
    /// Directory containing canonical auditor-signed relay epochs (`relay-<id>-epoch-<n>.to`).
    #[arg(long, value_name = "PATH")]
    pub metrics_dir: PathBuf,
    /// Ledger that must hold exactly the calculated payouts of the window, for example the
    /// staging ledger. Payouts outside the window are not compared.
    #[arg(long, value_name = "PATH")]
    pub state: Option<PathBuf>,
    /// Report output and verification.
    #[command(flatten)]
    pub report: RewardReportArgs,
    /// Emit pretty JSON instead of a compact payload.
    ///
    /// Ignored when `--output-format json` is used.
    #[arg(long, default_value_t = false)]
    pub pretty: bool,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct ShadowEpoch {
    relay_id: String,
    epoch: u32,
    /// Digest of the complete signed input file.
    input_blake3: String,
    compliance: String,
    verified_measurements: u64,
    missed_measurements: u64,
    score_per_mille: u64,
    /// Why the relay earns nothing. Absent for a payable epoch.
    skip_reason: Option<String>,
    payout_nanos: u128,
}

#[derive(Debug, PartialEq, Eq, norito::json::JsonSerialize)]
struct ShadowProblem {
    relay_id: String,
    epoch: u32,
    problem: String,
}

#[derive(Debug, Default, norito::json::JsonSerialize)]
struct ShadowRelay {
    relay_id: String,
    epochs: u64,
    payable_epochs: u64,
    payout_nanos: u128,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct ShadowReport {
    kind: String,
    clean: bool,
    tool_version: String,
    chain_id: String,
    network_id: String,
    budget_digest: String,
    first_epoch: u32,
    last_epoch: u32,
    expected_epochs: u64,
    /// Expected relay epochs without an input file.
    missing: Vec<ShadowProblem>,
    /// Inputs that failed verification or for which the two calculations differ.
    rejected: Vec<ShadowProblem>,
    /// Reports in the directory that no approved route in the window accounts for.
    unexpected: Vec<String>,
    /// Digest of the compared ledger.
    ledger_blake3: Option<String>,
    /// Payouts of the window that the ledger lacks, records differently than the signed evidence
    /// or records without an approved route in this budget.
    ledger_differences: Vec<ShadowProblem>,
    total_payout_nanos: u128,
    /// Gini coefficient of the per-relay totals.
    gini_per_mille: u128,
    top_relay_share_per_mille: u128,
    relays: Vec<ShadowRelay>,
    epochs: Vec<ShadowEpoch>,
}

/// Relay epochs that the approved routes require in the window, ordered by epoch and relay.
fn expected_epochs(
    budget: &RewardConfig,
    first: u32,
    last: u32,
) -> Result<BTreeMap<(u32, RelayId), &RelayPayoutRouteV1>> {
    ensure!(first <= last, "the shadow-run window is empty");
    let windows: Vec<_> = budget
        .payout_routes
        .iter()
        .map(|route| {
            (
                route,
                route.first_epoch.max(first),
                route.last_epoch.min(last),
            )
        })
        .filter(|(_, start, end)| start <= end)
        .collect();
    let count: u64 = windows
        .iter()
        .map(|(_, start, end)| u64::from(end - start) + 1)
        .sum();
    ensure!(
        (1..=MAX_SHADOW_EPOCHS).contains(&count),
        "the window covers {count} approved relay epochs (expected 1..={MAX_SHADOW_EPOCHS})"
    );
    Ok(windows
        .into_iter()
        .flat_map(|(route, start, end)| {
            (start..=end).map(move |epoch| ((epoch, route.bond.relay_id), route))
        })
        .collect())
}

/// Per-mille Gini coefficient. Zero when nothing was paid.
fn gini_per_mille(totals: &[u128]) -> Result<u128> {
    let mut sorted = totals.to_vec();
    sorted.sort_unstable();
    let overflow = || eyre!("shadow-run statistics left the u128 range");
    let count = sorted.len() as u128;
    let mut sum = 0_u128;
    let mut ranked = 0_u128;
    for (rank, value) in (1_u128..).zip(&sorted) {
        sum = sum.checked_add(*value).ok_or_else(overflow)?;
        ranked = value
            .checked_mul(2 * rank)
            .and_then(|value| ranked.checked_add(value))
            .ok_or_else(overflow)?;
    }
    if sum == 0 {
        return Ok(0);
    }
    // (2 * sum(rank * value) - (count + 1) * sum) / (count * sum)
    let even = sum.checked_mul(count + 1).ok_or_else(overflow)?;
    let spread = ranked.checked_sub(even).ok_or_else(overflow)?;
    Ok(spread.checked_mul(1_000).ok_or_else(overflow)?
        / sum.checked_mul(count).ok_or_else(overflow)?)
}

fn shadow_epoch(
    engine: &RelayRewardEngine,
    route: &RelayPayoutRouteV1,
    epoch: u32,
    path: &Path,
    now: u64,
) -> Result<(ShadowEpoch, RelayRewardInstructionV1)> {
    let report = read_finalized_epoch(path)?;
    ensure!(
        report.key() == (route.bond.relay_id, epoch),
        "the signed relay epoch differs from the file name"
    );
    let (reward, _) =
        engine.compute_reward(&report, &route.bond, route.beneficiary.clone(), now)?;
    let payout_nanos = exact_nanos(&reward.payout_amount)?;
    let evidence = report.evidence();
    let second = recompute(engine.config(), evidence)?;
    ensure!(
        second.score_per_mille == reward.reward_score && second.payout_nanos == payout_nanos,
        "the two calculations differ: score {} and {}, payout {payout_nanos} and {} nano-XOR",
        reward.reward_score,
        second.score_per_mille,
        second.payout_nanos
    );
    let row = ShadowEpoch {
        relay_id: relay_id_to_hex(route.bond.relay_id),
        epoch,
        // The decoder accepts only the canonical encoding, so this is the digest of the file.
        input_blake3: blake3::hash(&norito::encode_canonical(&report)?)
            .to_hex()
            .to_string(),
        compliance: compliance_label(evidence.compliance).to_owned(),
        verified_measurements: evidence.proofs.len() as u64,
        missed_measurements: evidence.missed.iter().map(|m| u64::from(m.count)).sum(),
        score_per_mille: reward.reward_score,
        skip_reason: metadata_get_string(&reward.metadata, "skip_reason"),
        payout_nanos,
    };
    Ok((row, reward))
}

/// Recorded payouts of a ledger that replays completely, and the digest of its file.
fn read_ledger(
    path: &Path,
) -> Result<(String, BTreeMap<(u32, RelayId), RelayRewardInstructionV1>)> {
    let bytes = read_state_bytes(path)?;
    let state = parse_incentives_state_snapshot(&bytes)?;
    accounting_service(&state)?;
    let payouts = state
        .payouts
        .into_iter()
        .map(|payout| ((payout.epoch, payout.relay_id), payout))
        .collect();
    Ok((blake3::hash(&bytes).to_hex().to_string(), payouts))
}

/// Compare a recorded payout with the instruction that the signed evidence gives.
fn ledger_problem(
    recorded: Option<&RelayRewardInstructionV1>,
    calculated: &RelayRewardInstructionV1,
) -> Option<String> {
    match recorded {
        None => Some("the ledger holds no payout for this epoch".to_owned()),
        Some(payout) if payout.payout_amount != calculated.payout_amount => Some(format!(
            "the ledger records {} XOR, the evidence gives {} XOR",
            payout.payout_amount, calculated.payout_amount
        )),
        Some(payout) if payout != calculated => {
            Some("the recorded payout differs from the evidence in its details".to_owned())
        }
        Some(_) => None,
    }
}

fn build_report(args: &IncentivesServiceShadowRunArgs, now: u64) -> Result<ShadowReport> {
    let mut config = read_reward_config(&args.config)?;
    // A shadow run must not append to the operator's metrics log.
    config.metrics_log_path = None;
    let approved = parse_approved_budget(&args.approved_budget)?;
    let engine = RelayRewardEngine::new(config, approved)
        .map_err(|err| eyre!("invalid reward configuration: {err}"))?;
    let budget = engine.config();
    let expected = expected_epochs(budget, args.first_epoch, args.last_epoch)?;

    let mut unexpected = Vec::new();
    for entry in fs::read_dir(&args.metrics_dir).wrap_err_with(|| {
        format!(
            "failed to read metrics directory `{}`",
            args.metrics_dir.display()
        )
    })? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if !is_epoch_file(Path::new(&name)) {
            continue;
        }
        // Reports outside the window are not part of this run.
        let known = parse_epoch_filename(&name).is_some_and(|(relay, epoch)| {
            !(args.first_epoch..=args.last_epoch).contains(&epoch)
                || expected.contains_key(&(epoch, relay))
        });
        if !known {
            unexpected.push(name);
        }
    }
    unexpected.sort();

    let ledger = args.state.as_deref().map(read_ledger).transpose()?;
    let mut ledger_differences: Vec<_> = ledger
        .iter()
        .flat_map(|(_, payouts)| payouts.keys())
        .filter(|(epoch, relay)| {
            (args.first_epoch..=args.last_epoch).contains(epoch)
                && !expected.contains_key(&(*epoch, *relay))
        })
        .map(|&(epoch, relay)| ShadowProblem {
            relay_id: relay_id_to_hex(relay),
            epoch,
            problem: "the ledger records a payout without an approved route in this budget"
                .to_owned(),
        })
        .collect();
    let (mut missing, mut rejected, mut epochs) = (Vec::new(), Vec::new(), Vec::new());
    let mut relays: BTreeMap<RelayId, ShadowRelay> = BTreeMap::new();
    for (&(epoch, relay), route) in &expected {
        let problem = |problem: String| ShadowProblem {
            relay_id: relay_id_to_hex(relay),
            epoch,
            problem,
        };
        let path = args.metrics_dir.join(epoch_filename(relay, epoch));
        if !path.try_exists()? {
            missing.push(problem("no finalized report".to_owned()));
            continue;
        }
        let (row, calculated) = match shadow_epoch(&engine, route, epoch, &path, now) {
            Ok(result) => result,
            Err(err) => {
                rejected.push(problem(format!("{err:#}")));
                continue;
            }
        };
        if let Some((_, payouts)) = &ledger {
            ledger_differences
                .extend(ledger_problem(payouts.get(&(epoch, relay)), &calculated).map(&problem));
        }
        let totals = relays.entry(relay).or_insert_with(|| ShadowRelay {
            relay_id: row.relay_id.clone(),
            ..ShadowRelay::default()
        });
        totals.epochs += 1;
        totals.payable_epochs += u64::from(row.payout_nanos > 0);
        totals.payout_nanos = totals
            .payout_nanos
            .checked_add(row.payout_nanos)
            .ok_or_else(|| eyre!("shadow-run payouts left the u128 range"))?;
        epochs.push(row);
    }
    let totals: Vec<_> = relays.values().map(|relay| relay.payout_nanos).collect();
    let total_payout_nanos = totals
        .iter()
        .try_fold(0_u128, |sum, value| sum.checked_add(*value))
        .ok_or_else(|| eyre!("shadow-run payouts left the u128 range"))?;
    let top_relay_share_per_mille = totals
        .iter()
        .max()
        .copied()
        .unwrap_or_default()
        .checked_mul(1_000)
        .ok_or_else(|| eyre!("shadow-run statistics left the u128 range"))?
        .checked_div(total_payout_nanos)
        .unwrap_or_default();
    Ok(ShadowReport {
        kind: reward_report::SHADOW_RUN_KIND.to_owned(),
        clean: missing.is_empty()
            && rejected.is_empty()
            && unexpected.is_empty()
            && ledger_differences.is_empty(),
        tool_version: args.report.tool_version()?,
        chain_id: budget.epoch_policy.chain_id.clone(),
        network_id: budget.epoch_policy.network_id.to_string(),
        budget_digest: hex::encode(approved),
        first_epoch: args.first_epoch,
        last_epoch: args.last_epoch,
        expected_epochs: expected.len() as u64,
        missing,
        rejected,
        unexpected,
        ledger_blake3: ledger.map(|(digest, _)| digest),
        ledger_differences,
        total_payout_nanos,
        gini_per_mille: gini_per_mille(&totals)?,
        top_relay_share_per_mille,
        relays: relays.into_values().collect(),
        epochs,
    })
}

impl Run for IncentivesServiceShadowRunArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let report = build_report(&self, unix_now())?;
        self.report
            .finish(context, &report, report.clean, self.pretty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::tests::{
        TestContext, initialize_incentives_state, sample_budget_id_hex, sample_metrics,
        sample_reward_config, write_metrics_file, write_reward_config_with_budget,
        write_sample_reward_config_file,
    };
    use iroha_crypto::KeyPair;

    /// Inputs for epochs 7 and 8 of the three approved relays.
    struct Window {
        config: tempfile::NamedTempFile,
        dir: tempfile::TempDir,
    }

    const RELAYS: [u8; 3] = [0x21, 0x43, 0xAB];

    impl Window {
        fn complete() -> Self {
            let window = Self {
                config: write_sample_reward_config_file(),
                dir: tempfile::tempdir().unwrap(),
            };
            for epoch in 7..=8 {
                for (index, relay) in (0_u32..).zip(RELAYS) {
                    // Relays earn 100, 75 and 50.
                    window.put(relay, epoch, 1_000 - 500 * u128::from(index));
                }
            }
            window
        }

        fn path(&self, relay: u8, epoch: u32) -> PathBuf {
            self.dir.path().join(epoch_filename([relay; 32], epoch))
        }

        fn put(&self, relay: u8, epoch: u32, bytes: u128) {
            let report = write_metrics_file(&RelayEpochMetricsV1 {
                relay_id: [relay; 32],
                epoch,
                verified_bandwidth_bytes: bytes,
                ..sample_metrics()
            });
            fs::copy(report.path(), self.path(relay, epoch)).unwrap();
        }

        fn args(&self) -> IncentivesServiceShadowRunArgs {
            IncentivesServiceShadowRunArgs {
                approved_budget: sample_budget_id_hex(),
                config: self.config.path().to_owned(),
                first_epoch: 7,
                last_epoch: 8,
                metrics_dir: self.dir.path().to_owned(),
                state: None,
                report: RewardReportArgs::default(),
                pretty: false,
            }
        }

        fn report(&self) -> ShadowReport {
            build_report(&self.args(), unix_now()).unwrap()
        }
    }

    #[test]
    fn incentives_shadow_run_covers_every_approved_relay_epoch() {
        let window = Window::complete();
        let report = window.report();
        assert!(report.clean);
        assert_eq!((report.expected_epochs, report.epochs.len()), (6, 6));
        assert_eq!(report.total_payout_nanos, 450_000_000_000);
        assert_eq!(report.budget_digest, sample_budget_id_hex());
        assert_eq!(report.top_relay_share_per_mille, 444);
        // Totals 100, 150 and 200: 2 * 100 / (3 * 450).
        assert_eq!(report.gini_per_mille, 148);
        let input = fs::read(window.path(RELAYS[0], 7)).unwrap();
        assert_eq!(
            report.epochs[0].input_blake3,
            blake3::hash(&input).to_hex().to_string()
        );
        // Nothing depends on the time of the run.
        let later = build_report(&window.args(), unix_now() + 1_000).unwrap();
        assert_eq!(
            norito::json::to_vec(&report).unwrap(),
            norito::json::to_vec(&later).unwrap()
        );
    }

    #[test]
    fn incentives_shadow_run_fails_on_gaps_and_unaccounted_reports() {
        let window = Window::complete();
        fs::remove_file(window.path(RELAYS[1], 8)).unwrap();
        // The relay has no approved route.
        fs::copy(window.path(RELAYS[0], 7), window.path(0x99, 7)).unwrap();
        fs::write(window.dir.path().join("relay-x-epoch-7.to"), b"x").unwrap();
        fs::write(window.dir.path().join("notes.log"), b"ignored").unwrap();
        // Another window's report is not a problem of this one.
        window.put(RELAYS[0], 9, 0);
        let mut args = window.args();
        let output = window.dir.path().join("report.json");
        args.report.report_out = Some(output.clone());
        let mut context = TestContext::new();
        let error = args.run(&mut context).unwrap_err();
        assert!(error.to_string().contains("unresolved problems"));
        assert!(!output.exists());
        let report: Value = norito::json::from_str(&context.outputs()[0]).unwrap();
        assert_eq!(report["clean"].as_bool(), Some(false));
        assert_eq!(report["missing"].as_array().unwrap().len(), 1);
        assert_eq!(report["missing"][0]["epoch"].as_u64(), Some(8));
        assert_eq!(
            report["missing"][0]["relay_id"].as_str(),
            Some(hex::encode([RELAYS[1]; 32]).as_str())
        );
        assert_eq!(report["unexpected"].as_array().unwrap().len(), 2);
        assert!(report["rejected"].as_array().unwrap().is_empty());
    }

    #[test]
    fn incentives_shadow_run_rejects_misplaced_and_changed_reports() {
        let window = Window::complete();
        // A genuine report under another epoch's name, and a report with one changed byte.
        fs::copy(window.path(RELAYS[0], 7), window.path(RELAYS[0], 8)).unwrap();
        let mut bytes = fs::read(window.path(RELAYS[1], 7)).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(window.path(RELAYS[1], 7), bytes).unwrap();
        let report = window.report();
        assert!(!report.clean);
        assert_eq!(report.epochs.len(), 4);
        let rejected: Vec<_> = report
            .rejected
            .iter()
            .map(|entry| (entry.epoch, entry.relay_id.clone()))
            .collect();
        assert_eq!(
            rejected,
            [
                (7, hex::encode([RELAYS[1]; 32])),
                (8, hex::encode([RELAYS[0]; 32]))
            ]
        );
        assert!(
            report.rejected[1]
                .problem
                .contains("differs from the file name")
        );
    }

    /// Ledger that paid every report of the window.
    fn paid_ledger(window: &Window, path: &Path) -> IncentivesState {
        initialize_incentives_state(window.config.path(), path);
        let (mut state, mut service) = load_accounting_state(path).unwrap();
        let routes = service.reward_engine().config().payout_routes.clone();
        for epoch in 7..=8 {
            for (relay, route) in RELAYS.iter().zip(&routes) {
                let report = read_finalized_epoch(&window.path(*relay, epoch)).unwrap();
                let outcome = service
                    .process_epoch(&report, &route.bond, route.beneficiary.clone(), unix_now())
                    .unwrap();
                store_payout_instruction(&mut state, &outcome.instruction);
            }
        }
        state
    }

    #[test]
    fn incentives_shadow_run_compares_a_ledger_with_the_evidence() {
        let window = Window::complete();
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("ledger.json");
        let mut state = paid_ledger(&window, &path);
        let compare = |state: &IncentivesState| {
            save_incentives_state(&path, state).unwrap();
            let args = IncentivesServiceShadowRunArgs {
                state: Some(path.clone()),
                ..window.args()
            };
            build_report(&args, unix_now()).unwrap()
        };
        let report = compare(&state);
        assert!(report.clean, "{:?}", report.ledger_differences);
        assert_eq!(
            report.ledger_blake3.unwrap(),
            blake3::hash(&fs::read(&path).unwrap()).to_hex().to_string()
        );

        // Every edit below still replays as a valid ledger, so only the evidence exposes it.
        let mut raised = state.clone();
        raised.payouts[2].payout_amount = 60_u32.into();
        let report = compare(&raised);
        assert!(!report.clean);
        assert_eq!(
            report.ledger_differences,
            [ShadowProblem {
                relay_id: hex::encode([RELAYS[2]; 32]),
                epoch: 7,
                problem: "the ledger records 60 XOR, the evidence gives 50 XOR".to_owned(),
            }]
        );
        let mut rescored = state.clone();
        rescored.payouts[0].reward_score -= 1;
        assert_eq!(compare(&rescored).ledger_differences.len(), 1);
        state.payouts.remove(5);
        let report = compare(&state);
        assert!(!report.clean);
        assert_eq!(report.ledger_differences[0].epoch, 8);
        assert!(report.ledger_differences[0].problem.contains("no payout"));
    }

    #[test]
    fn incentives_shadow_run_reports_ledger_payouts_without_a_route() {
        let window = Window::complete();
        let files = tempfile::tempdir().unwrap();
        let ledger = files.path().join("ledger.json");
        let mut state = paid_ledger(&window, &ledger);
        let run = |config: &Path, digest: String, first_epoch| {
            let args = IncentivesServiceShadowRunArgs {
                approved_budget: digest,
                config: config.to_owned(),
                first_epoch,
                state: Some(ledger.clone()),
                ..window.args()
            };
            build_report(&args, unix_now()).unwrap()
        };
        // The payout of epoch 7 is outside this window.
        state.payouts.remove(0);
        save_incentives_state(&ledger, &state).unwrap();
        assert!(run(window.config.path(), sample_budget_id_hex(), 8).clean);

        // This budget pays the last relay from epoch 8. The ledger paid it for epoch 7 as well.
        let mut later = sample_reward_config();
        later.payout_routes[2].first_epoch = 8;
        let digest = later.budget_digest().unwrap();
        later.budget_approval_id = Some(digest);
        let config = files.path().join("later.json");
        let json = norito::json::to_vec(&RewardConfigState::from(&later)).unwrap();
        fs::write(&config, json).unwrap();
        let report = run(&config, hex::encode(digest), 7);
        assert!(!report.clean);
        assert_eq!(
            report.ledger_differences,
            [ShadowProblem {
                relay_id: hex::encode([RELAYS[2]; 32]),
                epoch: 7,
                problem: "the ledger records a payout without an approved route in this budget"
                    .to_owned(),
            }]
        );
    }

    #[test]
    fn incentives_shadow_run_needs_an_approved_nonempty_window() {
        let window = Window::complete();
        for (first, last) in [(8, 7), (11, 20)] {
            let args = IncentivesServiceShadowRunArgs {
                first_epoch: first,
                last_epoch: last,
                ..window.args()
            };
            assert!(build_report(&args, unix_now()).is_err());
        }
        let args = IncentivesServiceShadowRunArgs {
            approved_budget: "11".repeat(32),
            ..window.args()
        };
        assert!(build_report(&args, unix_now()).is_err());
    }

    #[test]
    fn incentives_shadow_run_rejects_a_config_without_budget_id() {
        let window = Window::complete();
        let unapproved = write_reward_config_with_budget(None);
        let args = IncentivesServiceShadowRunArgs {
            config: unapproved.path().to_owned(),
            ..window.args()
        };
        let error = build_report(&args, unix_now()).unwrap_err();
        assert!(
            error.to_string().contains("budget_approval_id is required"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn incentives_shadow_report_is_signed_and_verified_by_recalculation() {
        let window = Window::complete();
        let files = tempfile::tempdir().unwrap();
        let output = files.path().join("report.json");
        let signature = files.path().join("report.sig");
        let mut context = TestContext::new();
        let mut args = window.args();
        args.report.report_out = Some(output.clone());
        args.run(&mut context).unwrap();
        IncentivesServiceSignReportArgs {
            report: output.clone(),
            signature_out: signature.clone(),
        }
        .run(&mut context)
        .unwrap();
        let verify = |key: String| {
            let mut args = window.args();
            args.report = RewardReportArgs {
                report_out: None,
                verify_report: Some(output.clone()),
                signature: Some(signature.clone()),
                public_key: Some(key),
            };
            args.run(&mut TestContext::new())
        };
        let signer = context.config().key_pair.public_key().to_string();
        verify(signer.clone()).unwrap();
        let stranger = KeyPair::try_random().unwrap().public_key().to_string();
        let error = verify(stranger).unwrap_err();
        assert!(error.to_string().contains("signature does not verify"));

        // A signature over an edited report does not help: verification recalculates it.
        let genuine = fs::read(&output).unwrap();
        let edited = String::from_utf8(genuine.clone())
            .unwrap()
            .replace("450000000000", "450000000001");
        assert_ne!(edited.as_bytes(), genuine);
        fs::remove_file(&signature).unwrap();
        fs::write(&output, edited).unwrap();
        IncentivesServiceSignReportArgs {
            report: output.clone(),
            signature_out: signature.clone(),
        }
        .run(&mut context)
        .unwrap();
        let error = verify(signer.clone()).unwrap_err();
        assert!(error.to_string().contains("differs from the recalculated"));

        // A changed input changes the report.
        fs::write(&output, genuine).unwrap();
        window.put(RELAYS[0], 7, 10);
        let error = verify(signer).unwrap_err();
        assert!(error.to_string().contains("differs from the recalculated"));
    }

    #[test]
    fn incentives_gini_matches_known_distributions() {
        for (totals, gini) in [
            (&[][..], 0),
            (&[0, 0], 0),
            (&[5, 5, 5], 0),
            (&[0, 10], 500),
            (&[3, 1], 250),
        ] {
            assert_eq!(gini_per_mille(totals).unwrap(), gini);
        }
        assert!(gini_per_mille(&[u128::MAX, 1]).is_err());
    }
}
