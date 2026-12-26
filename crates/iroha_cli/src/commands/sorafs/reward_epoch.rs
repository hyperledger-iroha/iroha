//! Independent auditor workflow and bounded canonical reward input.
use super::*;
use sorafs_orchestrator::incentives::{MAX_FINALIZED_EPOCH_BYTES, RelayEpochEvidenceV1};

/// Calculate the canonical proposal digest. No authorization is issued by this command.
#[derive(clap::Args, Debug)]
pub struct IncentivesBudgetDigestArgs {
    /// Proposed reward configuration and registered payment routes.
    #[arg(long, value_name = "PATH")]
    pub config: PathBuf,
}

impl Run for IncentivesBudgetDigestArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let mut config = read_reward_config(&self.config)?;
        let digest = config.budget_digest()?;
        config.budget_approval_id = Some(digest);
        let parameter = config.budget_parameter()?;
        let candidate = hex::encode(digest);
        context.print_data(&norito::json!({
            "candidate_budget_digest": candidate,
            "candidate_parameter": parameter,
        }))
    }
}

/// Close a reviewed epoch using the auditor's configured signing identity.
#[derive(clap::Args, Debug)]
pub struct IncentivesFinalizeArgs {
    /// Independently obtained Parliament approval for the exact reward budget and routes.
    #[arg(long = "approved-budget", value_name = "HEX")]
    pub approved_budget: String,
    /// Approved reward configuration, including auditor and measurement verifier roster.
    #[arg(long, value_name = "PATH")]
    pub config: PathBuf,
    /// Auditor-observed uptime, compliance and signed measurements as RelayEpochEvidenceV1 JSON.
    #[arg(long, value_name = "PATH")]
    pub evidence: PathBuf,
    /// Directory where the immutable, canonical payout input is published.
    #[arg(long, value_name = "PATH")]
    pub out_dir: PathBuf,
}

impl Run for IncentivesFinalizeArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let config = read_reward_config(&self.config)?;
        config.validate()?;
        require_chain(&config.epoch_policy, context)?;
        if config.budget_approval_id != Some(parse_approved_budget(&self.approved_budget)?) {
            return Err(eyre!("reward budget differs from the independent approval"));
        }
        let bytes = read_epoch_bytes(&self.evidence)?;
        let limits = norito::canonical_decode_limits(bytes.len());
        norito::json::preflight_slice(
            &bytes,
            norito::json::JsonPreflightLimits::from_decode_limits(
                MAX_FINALIZED_EPOCH_BYTES,
                limits,
            ),
        )
        .map_err(|err| eyre!("invalid relay epoch evidence JSON: {err}"))?;
        let evidence: RelayEpochEvidenceV1 =
            norito::with_decode_limits_scope(limits, || norito::json::from_slice(&bytes))
                .wrap_err("failed to decode auditor evidence")?;
        config.payout_route(evidence.relay_id, evidence.epoch)?;
        let report = FinalizedRelayEpochV1::finalize(
            &config.epoch_policy,
            config
                .budget_approval_id
                .ok_or_else(|| eyre!("missing budget approval"))?,
            evidence,
            &context.config().key_pair,
            unix_now(),
        )?;
        let (relay, epoch) = report.key();
        fs::create_dir_all(&self.out_dir)?;
        let destination = self.out_dir.join(epoch_filename(relay, epoch));
        let mut staged = tempfile::NamedTempFile::new_in(&self.out_dir)?;
        staged.write_all(&norito::encode_canonical(&report)?)?;
        staged.as_file().sync_all()?;
        staged
            .persist_noclobber(&destination)
            .wrap_err("could not publish finalized epoch without overwriting an existing report")?;
        #[cfg(unix)]
        fs::File::open(&self.out_dir)?.sync_all()?;
        context.println(format_args!(
            "Finalized relay epoch at {}",
            destination.display()
        ))
    }
}

pub(super) fn require_submission_authority<C: RunContext>(
    budget: &RewardConfig,
    context: &C,
) -> Result<()> {
    require_chain(&budget.epoch_policy, context)?;
    if context.config().account != budget.treasury_account
        || context.input_instructions()
        || context.output_instructions()
    {
        return Err(eyre!(
            "payout submission requires the approved treasury client and an exclusive transfer batch"
        ));
    }
    Ok(())
}

fn require_chain<C: RunContext>(policy: &RelayEpochPolicyV1, context: &C) -> Result<()> {
    if !context.has_client_config()
        || policy.chain_id != context.config().chain.as_str()
        || policy.network_id != context.config().network_id
    {
        return Err(eyre!(
            "reward policy network or chain does not match the signing client"
        ));
    }
    Ok(())
}

pub(super) fn epoch_filename(relay: RelayId, epoch: u32) -> String {
    format!("relay-{}-epoch-{epoch}.to", hex::encode(relay))
}

/// Only `.to` files are payout inputs. Staging and log files are ignored.
pub(super) fn is_epoch_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("to"))
}

/// Inverse of [`epoch_filename`]. `None` for every other spelling.
pub(super) fn parse_epoch_filename(name: &str) -> Option<(RelayId, u32)> {
    let (relay, epoch) = name
        .strip_prefix("relay-")?
        .strip_suffix(".to")?
        .split_once("-epoch-")?;
    let relay = relay_id_from_hex(relay).ok()?;
    let epoch = epoch.parse().ok()?;
    (name == epoch_filename(relay, epoch)).then_some((relay, epoch))
}

fn read_epoch_bytes(path: &Path) -> Result<Vec<u8>> {
    let mut file =
        fs::File::open(path).wrap_err_with(|| format!("opening epoch file {}", path.display()))?;
    if !file.metadata()?.is_file() {
        return Err(eyre!("expected a regular relay epoch file"));
    }
    let bytes = crate::read_cli_input_bounded(&mut file, MAX_FINALIZED_EPOCH_BYTES, "relay epoch")?;
    if bytes.is_empty() {
        return Err(eyre!("relay epoch file is empty"));
    }
    Ok(bytes)
}

pub(super) fn read_finalized_epoch(path: &Path) -> Result<FinalizedRelayEpochV1> {
    let bytes = read_epoch_bytes(path)?;
    norito::decode_canonical(&bytes).wrap_err("expected a canonical signed FinalizedRelayEpochV1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incentives_epoch_names_have_one_spelling() {
        let relay = [0xAB; 32];
        let name = epoch_filename(relay, 7);
        assert_eq!(parse_epoch_filename(&name), Some((relay, 7)));
        let hex = "ab".repeat(32);
        for other in [
            format!("relay-{hex}-epoch-07.to"),
            format!("relay-{hex}-epoch-+7.to"),
            format!("relay-{}-epoch-7.to", hex.to_uppercase()),
            format!("relay-{hex}-epoch-7.123.to"),
            format!("relay-{hex}-epoch-7.TO"),
            format!("relay-{hex}-epoch-4294967296.to"),
            format!("relay-{}-epoch-7.to", "ab".repeat(31)),
            "epoch-7.to".to_owned(),
        ] {
            assert_eq!(parse_epoch_filename(&other), None, "{other}");
        }
        assert!(is_epoch_file(Path::new("a.to")) && is_epoch_file(Path::new("a.TO")));
        assert!(!is_epoch_file(Path::new("a.to.log")) && !is_epoch_file(Path::new("a")));
    }
}
