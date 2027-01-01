//! One ledger carried through its real notice and earning month by separate sessions.
//!
//! A session founds the ledger or reopens its original stores, does every step the real
//! calendar allows, stops all validators cleanly and records what it waits for. Where the
//! ledger stands is read from certified blocks and proved registries; the files beside the
//! stores only hold what no ledger can: seat custody and the deployed contract code.

use super::*;
use iroha_test_network::DurableNetworkDirectory;
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::{
    io::Write as _,
    os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _},
    path::Path,
};

/// Absolute owner-only directory of one ledger, chosen by its operator.
const WORKSPACE: &str = "IROHA_STAKING_LEDGER_DIR";
const NETWORK: &str = "network";
const FOUNDATION: &str = "foundation.json";
const STATUS: &str = "status.json";
const POOL: &str = "pool.to";
const WRAPPER: &str = "wrapper.to";
const VERSION: u16 = 1;

/// Current time of this machine, which also stamps the ledger's blocks.
pub fn unix_ms() -> Result<u64> {
    Ok(u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis(),
    )?)
}

/// What a later process cannot read from the ledger. It holds seat secrets.
#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Foundation {
    version: u16,
    binding: ValidationFeeTreasuryPayoutBindingV1,
    custody: Vec<SeatCustody>,
}

/// Public outcome of one session, for the operator and the driving script.
#[derive(JsonSerialize)]
struct Status {
    version: u16,
    network_id: String,
    height: u64,
    step: String,
    /// Real time before which another session has nothing to do.
    resume_at_ms: Option<u64>,
    collected_minor: u64,
    converted_minor: u64,
    /// Directory of the exported evidence, once the ledger is complete.
    evidence: Option<String>,
}

/// The one thing the ledger needs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    EnactPayout,
    EnactPrice,
    PayBeforeActivation,
    AwaitActivation(u64),
    Charge,
    AwaitMonthClose(u64),
    Settle,
    Claim,
    Complete,
}

impl Step {
    const fn name(self) -> &'static str {
        match self {
            Self::EnactPayout => "enact-payout",
            Self::EnactPrice => "enact-price",
            Self::PayBeforeActivation => "pay-before-activation",
            Self::AwaitActivation(_) => "await-activation",
            Self::Charge => "charge",
            Self::AwaitMonthClose(_) => "await-month-close",
            Self::Settle => "settle",
            Self::Claim => "claim",
            Self::Complete => "complete",
        }
    }

    const fn resume_at_ms(self) -> Option<u64> {
        match self {
            Self::AwaitActivation(at) | Self::AwaitMonthClose(at) => Some(at),
            _ => None,
        }
    }
}

/// Certified facts that decide the next step.
#[derive(Clone, Copy, Debug, Default)]
struct Facts {
    payout_enacted: bool,
    /// First instant of the enacted price.
    effective_from_ms: Option<u64>,
    /// Whether the payments before activation were already made.
    paid_before_activation: bool,
    /// Start of the last month in which the complete set of payments was charged.
    charged_month_ms: Option<u64>,
    /// Whether every fee of a closed month was converted.
    settled: bool,
    /// Whether every staker claimed once and had its replay refused.
    claimed: bool,
}

impl Facts {
    /// The calendar decides every wait: no step may run before its published time.
    fn next(self, now_ms: u64) -> Result<Step> {
        if !self.payout_enacted {
            return Ok(Step::EnactPayout);
        }
        let Some(effective) = self.effective_from_ms else {
            return Ok(Step::EnactPrice);
        };
        if now_ms < effective {
            return Ok(if self.paid_before_activation {
                Step::AwaitActivation(effective)
            } else {
                Step::PayBeforeActivation
            });
        }
        let Some(month) = self.charged_month_ms else {
            return Ok(Step::Charge);
        };
        let (_, closes) = honiara_month_bounds(month).map_err(|error| eyre!(error))?;
        Ok(if now_ms < closes {
            Step::AwaitMonthClose(closes)
        } else if self.claimed {
            Step::Complete
        } else if self.settled {
            Step::Claim
        } else {
            Step::Settle
        })
    }
}

/// Write one owner-only file completely, or leave the previous one in place.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let staged = path.with_extension("staged");
    match fs::remove_file(&staged) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&staged, path).map_err(Into::into)
}

/// The operator's directory. A missing one is an error, so a session never passes unrun.
fn workspace() -> Result<PathBuf> {
    let root = PathBuf::from(
        std::env::var_os(WORKSPACE).ok_or_else(|| eyre!("{WORKSPACE} names no workspace"))?,
    );
    ensure!(
        root.is_absolute() && root.canonicalize()? == root,
        "the workspace must be an absolute path without symlinks"
    );
    ensure!(
        fs::metadata(&root)?.permissions().mode() & 0o077 == 0,
        "the workspace holds validator secrets and must be private to its owner"
    );
    Ok(root)
}

/// One open session over a founded ledger.
struct Session<'a> {
    ledger: &'a Ledger<'a>,
    binding: &'a ValidationFeeTreasuryPayoutBindingV1,
}

impl Session<'_> {
    async fn price(&self) -> Result<(bool, Option<ValidationFeePolicyV1>)> {
        let height = self.ledger.height().await?;
        let proof = self.ledger.authenticate(&self.ledger.admin).await?;
        if proof.final_page.registry.is_none() {
            return Ok((false, None));
        }
        let registry = self.ledger.registry_everywhere(height).await?;
        if let Some(entry) = registry.payout_policies.head() {
            ensure!(
                entry.payout_binding == *self.binding,
                "the ledger enacted another payout lifecycle than it was founded with"
            );
        }
        Ok((
            registry.payout_policies.head().is_some(),
            registry.head().map(|entry| entry.policy.clone()),
        ))
    }

    /// Fees of already closed months, and all fees, in hundredths of the payment currency.
    async fn collected(&self) -> Result<(u64, u64)> {
        let (month, _) = honiara_month_bounds(unix_ms()?).map_err(|error| eyre!(error))?;
        let receipts = fees::Desk::new(self.ledger, self.binding, None)?
            .audit()
            .await?;
        let sum = |closed_only: bool| {
            receipts
                .iter()
                .filter(|receipt| !closed_only || receipt.billing_month_start_ms < month)
                .map(|receipt| receipt.collected_minor)
                .sum::<u64>()
        };
        Ok((sum(true), sum(false)))
    }

    async fn facts(&self, price: Option<&ValidationFeePolicyV1>, payout: bool) -> Result<Facts> {
        let mut facts = Facts {
            payout_enacted: payout,
            effective_from_ms: price.map(|policy| policy.effective_from_ms),
            ..Facts::default()
        };
        if price.is_none() {
            return Ok(facts);
        }
        let desk = fees::Desk::new(self.ledger, self.binding, price)?;
        facts.paid_before_activation = desk.paid_before_activation().await?;
        let history = self.ledger.history(self.ledger.height().await?).await?;
        facts.charged_month_ms = fees::charged_month(&history)?;
        if facts.charged_month_ms.is_some() {
            let settlement = rewards::Settlement::new(self.ledger, self.binding);
            let (closed, _) = self.collected().await?;
            facts.settled = settlement.converted_minor().await? >= closed;
            facts.claimed = settlement.claimed(&history)?;
        }
        Ok(facts)
    }

    /// Do every step the calendar allows and return the one that must wait.
    async fn advance(&self, root: &Path) -> Result<Step> {
        let mut previous = None;
        loop {
            let (payout, price) = self.price().await?;
            let step = self.facts(price.as_ref(), payout).await?.next(unix_ms()?)?;
            self.record(root, step, None).await?;
            eprintln!("staking ledger step: {}", step.name());
            ensure!(
                previous != Some(step),
                "{} finished without its certified effect",
                step.name()
            );
            previous = Some(step);
            let desk = fees::Desk::new(self.ledger, self.binding, price.as_ref())?;
            let settlement = rewards::Settlement::new(self.ledger, self.binding);
            match step {
                Step::EnactPayout => {
                    self.ledger.enact_payout(self.binding).await?;
                }
                Step::EnactPrice => {
                    self.ledger.enact_pricing(self.binding).await?;
                }
                Step::PayBeforeActivation => desk.before_activation().await?,
                Step::Charge => desk.charge().await?,
                Step::Settle => settlement.settle(self.collected().await?.0).await?,
                Step::Claim => settlement.claim().await?,
                Step::AwaitActivation(_) | Step::AwaitMonthClose(_) | Step::Complete => {
                    return Ok(step);
                }
            }
        }
    }

    async fn record(&self, root: &Path, step: Step, evidence: Option<String>) -> Result<()> {
        let (_, price) = self.price().await?;
        let (collected_minor, converted_minor) = if price.is_some() {
            (
                self.collected().await?.1,
                rewards::Settlement::new(self.ledger, self.binding)
                    .converted_minor()
                    .await?,
            )
        } else {
            (0, 0)
        };
        let status = Status {
            version: VERSION,
            network_id: hex::encode(self.ledger.network.network_id().as_bytes()),
            height: self.ledger.height().await?,
            step: step.name().to_owned(),
            resume_at_ms: step.resume_at_ms(),
            collected_minor,
            converted_minor,
            evidence,
        };
        write_private(&root.join(STATUS), &norito::json::to_vec(&status)?)
    }

    /// Require the same registry, receipts, balances and claims from every restarted peer.
    async fn survives_restart(&self, step: Step) -> Result<()> {
        let height = self.ledger.height().await?;
        let before = (self.price().await?, self.collected().await?.1);
        shutdown_all_cleanly(self.ledger.network).await?;
        self.ledger.network.start_all().await?;
        self.ledger.network.ensure_blocks(height).await?;
        ensure!(
            (self.price().await?, self.collected().await?.1) == before,
            "a restarted validator replayed another fee history"
        );
        if step == Step::Complete {
            rewards::Settlement::new(self.ledger, self.binding)
                .audit_claims()
                .await?;
        }
        Ok(())
    }
}

/// Create the ledger, its customers and its deployed conversion, then retain its custody.
async fn found(network: &Network, root: &Path) -> Result<Foundation> {
    let (dkg, _) = boot_genesis_beacon(network).await?;
    let ledger = Ledger::open(network).await?;
    let deployment = establish(&ledger).await?;
    let foundation = Foundation {
        version: VERSION,
        binding: deployment.binding,
        custody: genesis_custody(network, &dkg)?,
    };
    write_private(&root.join(POOL), &deployment.pool_code)?;
    write_private(&root.join(WRAPPER), &deployment.wrapper_code)?;
    // Written last: without it the directory holds no ledger that can be continued.
    write_private(
        &root.join(FOUNDATION),
        &Zeroizing::new(norito::json::to_vec(&foundation)?),
    )?;
    Ok(foundation)
}

/// Start the original stores again with each seat's own retained credential.
async fn reopen(network: &Network, root: &Path) -> Result<Foundation> {
    // This session may start the peers here, for replay and for the final evidence record.
    network.ensure_durable_restart(3)?;
    let bytes = Zeroizing::new(fs::read(root.join(FOUNDATION))?);
    let foundation: Foundation = norito::json::from_slice(&bytes)?;
    ensure!(
        foundation.version == VERSION,
        "unsupported ledger foundation"
    );
    provision_custody(network, &foundation.custody).await?;
    network.start_all().await?;
    Ok(foundation)
}

/// Never create a second network over an earlier ledger's remaining files.
fn founding_session(root: &Path) -> Result<bool> {
    match fs::symlink_metadata(root.join(NETWORK)) {
        Ok(network) => {
            ensure!(
                network.is_dir()
                    && fs::symlink_metadata(root.join(FOUNDATION)).is_ok_and(|info| info.is_file()),
                "the founding session never finished; found another ledger in a new workspace"
            );
            return Ok(false);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    for name in [FOUNDATION, STATUS, POOL, WRAPPER] {
        match fs::symlink_metadata(root.join(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(eyre!(
                    "cannot found a ledger while {name} remains without its network"
                ));
            }
        }
    }
    Ok(true)
}

/// Every session replays the votes without snapshots. The retained recipe
/// restores the validator configuration but carries no harness timeouts.
fn session_network(directory: &Path, founding: bool) -> Result<NetworkBuilder> {
    let builder = if founding {
        genesis()?
            .with_base_seed(&format!("staking-ledger-{}", unix_ms()?))
            .with_durable_directory(DurableNetworkDirectory::create(directory)?)
    } else {
        NetworkBuilder::from_durable_directory(DurableNetworkDirectory::open(directory)?)?
    };
    Ok(builder.with_peer_startup_timeout(WAIT))
}

/// Run one session. The ledger is stopped cleanly whatever its outcome.
pub async fn run() -> Result<()> {
    init_instruction_registry();
    let root = workspace()?;
    let founding = founding_session(&root)?;
    let builder = session_network(&root.join(NETWORK), founding)?;
    let network = sandbox::build_network_or_skip(builder, "staking-ledger")
        .ok_or_else(|| eyre!("the staking ledger requires four real peers"))?;
    let session = async {
        let foundation = if founding {
            found(&network, &root).await?
        } else {
            reopen(&network, &root).await?
        };
        let ledger = Ledger::open(&network).await?;
        let session = Session {
            ledger: &ledger,
            binding: &foundation.binding,
        };
        let step = session.advance(&root).await?;
        session.survives_restart(step).await?;
        if step == Step::Complete {
            let height = ledger.height().await?;
            // The archive reads stopped stores. Every other step leaves its validators to the
            // single closing shutdown below, which refuses peers that have already stopped.
            shutdown_all_cleanly(&network).await?;
            let name = format!("evidence-{height}");
            let archive = root.join(&name);
            if !archive.exists() {
                committee_fee_replay::archive(&network, &archive, height)?;
            }
            network.start_all().await?;
            session.record(&root, step, Some(name)).await?;
        }
        Ok(())
    };
    let result = Box::pin(session).await;
    let shutdown = shutdown_all_cleanly(&network).await;
    let result = match (result, shutdown) {
        (Ok(()), shutdown) => shutdown,
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(closure)) => {
            Err(error).wrap_err(format!("the ledger's shutdown also failed: {closure:#}"))
        }
    };
    Box::pin(network.shutdown_and_release()).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_sessions_allow_full_replay_of_the_same_genesis() -> Result<()> {
        init_instruction_registry();
        let scratch = tempfile::tempdir()?;
        let directory = scratch.path().join(NETWORK);
        let founded = session_network(&directory, true)?.build();
        assert_eq!(founded.peer_startup_timeout(), WAIT);
        let original = founded.native_genesis_provisioning_bundle()?.block_hash;
        drop(founded);

        let reopened = session_network(&directory, false)?.build();
        assert_eq!(reopened.peer_startup_timeout(), WAIT);
        assert_eq!(
            reopened.native_genesis_provisioning_bundle()?.block_hash,
            original
        );
        Ok(())
    }

    #[test]
    fn every_step_waits_for_its_certified_facts_and_the_real_calendar() -> Result<()> {
        // 2027-02-01T00:00 in Honiara, and the month after it.
        let (effective, closes) =
            honiara_month_bounds(1_802_000_000_000).map_err(|error| eyre!(error))?;
        let before = effective - 1;
        let mut facts = Facts::default();
        ensure!(facts.next(before)? == Step::EnactPayout);
        facts.payout_enacted = true;
        ensure!(facts.next(before)? == Step::EnactPrice);
        facts.effective_from_ms = Some(effective);
        ensure!(facts.next(before)? == Step::PayBeforeActivation);
        ensure!(
            facts.next(effective)? == Step::Charge,
            "missed early payments must not hold back the charge"
        );
        facts.paid_before_activation = true;
        ensure!(facts.next(before)? == Step::AwaitActivation(effective));
        ensure!(facts.next(effective)? == Step::Charge);
        facts.charged_month_ms = Some(effective);
        ensure!(facts.next(closes - 1)? == Step::AwaitMonthClose(closes));
        ensure!(
            facts.next(closes)? == Step::Settle,
            "an open month must not be settled, and a closed one must"
        );
        facts.settled = true;
        ensure!(facts.next(closes)? == Step::Claim);
        facts.claimed = true;
        ensure!(facts.next(closes)? == Step::Complete);
        // Maintenance of a later month must not reopen a completed settlement.
        facts.settled = false;
        ensure!(facts.next(closes)? == Step::Complete);
        ensure!(
            facts.next(closes - 1)? == Step::AwaitMonthClose(closes),
            "claims recorded before the month closed cannot complete the ledger"
        );
        Ok(())
    }

    #[test]
    fn founding_refuses_to_replace_a_missing_or_unfinished_network() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path();
        ensure!(founding_session(root)?);
        for name in [FOUNDATION, STATUS, POOL, WRAPPER] {
            let path = root.join(name);
            fs::write(&path, b"retained")?;
            ensure!(founding_session(root).is_err());
            ensure!(fs::read(&path)? == b"retained");
            fs::remove_file(path)?;
        }
        fs::create_dir(root.join(NETWORK))?;
        ensure!(founding_session(root).is_err());
        fs::write(root.join(FOUNDATION), b"retained")?;
        ensure!(!founding_session(root)?);
        Ok(())
    }

    #[test]
    fn founding_rejects_linked_network_foundation_and_orphan_wrapper() -> Result<()> {
        use std::os::unix::fs::symlink;
        let scratch = tempfile::tempdir()?;
        let root = scratch.path();
        symlink("missing", root.join(WRAPPER))?;
        ensure!(founding_session(root).is_err());
        fs::remove_file(root.join(WRAPPER))?;
        fs::write(root.join(FOUNDATION), b"retained")?;
        symlink(root, root.join(NETWORK))?;
        ensure!(founding_session(root).is_err());
        fs::remove_file(root.join(NETWORK))?;
        fs::create_dir(root.join(NETWORK))?;
        fs::rename(root.join(FOUNDATION), root.join("other"))?;
        symlink("other", root.join(FOUNDATION))?;
        ensure!(founding_session(root).is_err());
        Ok(())
    }

    #[test]
    fn private_files_are_owner_only_and_replaced_whole() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("status.json");
        for content in [b"first".as_slice(), b"second"] {
            write_private(&path, content)?;
            ensure!(fs::read(&path)? == content);
            ensure!(fs::metadata(&path)?.permissions().mode() & 0o777 == 0o600);
        }
        ensure!(fs::read_dir(scratch.path())?.count() == 1);
        Ok(())
    }
}
