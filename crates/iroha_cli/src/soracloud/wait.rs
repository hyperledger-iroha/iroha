//! Save the confirmed transaction before follow-up reads and resume observation with GETs only.
use super::*;
use iroha_torii_shared::soracloud_status::InrouSlotReadiness;
use readiness::ExpectedInrouRevision;

const RECEIPT_DOMAIN: &[u8] = b"iroha.soracloud.inrou.wait.v1\0";
const RECEIPT_LIMIT: usize = 1024 * 1024;

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AppRevision {
    app_name: Name,
    app_version: String,
    manifest_hash: Hash,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Release {
    schema_version: u16,
    network_id: String,
    submission: SoracloudMutationSubmissionReceiptV1,
    #[norito(required)]
    app: Option<AppRevision>,
    services: Vec<ExpectedInrouRevision>,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Receipt {
    release: Release,
    publisher: ManifestProvenance,
}

/// Retain the original private parent through submission. Never replace another release.
pub(super) struct ReceiptOutput {
    directory: iroha_fs::PrivateDirectory,
    name: std::ffi::OsString,
}

impl ReceiptOutput {
    fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(eyre!("an Inrou release receipt requires an absolute path"));
        }
        let name = path
            .file_name()
            .ok_or_else(|| eyre!("expected a receipt file name"))?;
        let directory = iroha_fs::PrivateDirectory::open(
            path.parent()
                .ok_or_else(|| eyre!("expected a receipt directory"))?,
        )
        .wrap_err("open owner-only Inrou release receipt directory")?;
        Ok(Self {
            directory,
            name: name.to_owned(),
        })
    }

    pub(super) fn prepare(path: Option<&Path>, has_inrou: bool) -> Result<Option<Self>> {
        let Some(path) = path else { return Ok(None) };
        if !has_inrou {
            return Err(eyre!(
                "--receipt-out requires an Inrou service in this release"
            ));
        }
        let output = Self::open(path)?;
        if output
            .directory
            .read_optional(&output.name, RECEIPT_LIMIT)?
            .is_some()
        {
            return Err(eyre!(
                "--receipt-out already exists. Use soracloud wait to check a submitted release"
            ));
        }
        Ok(Some(output))
    }

    pub(super) fn save(
        self,
        payload: &json::Value,
        app: Option<&SoraAppInfraManifestV1>,
        services: Vec<ExpectedInrouRevision>,
    ) -> Result<()> {
        let submission = decode_soracloud_submission_receipt(payload)?;
        let tx = submission.submitted_tx_hash;
        let write = || -> Result<()> {
            let config = soracloud_submission_config()?;
            let release = Release {
                schema_version: 1,
                network_id: config.network_id.to_string(),
                submission,
                app: app.map(|manifest| AppRevision {
                    app_name: manifest.app_name.clone(),
                    app_version: manifest.app_version.clone(),
                    manifest_hash: manifest.manifest_hash(),
                }),
                services,
            };
            let publisher = signed_manifest_provenance(
                &config.key_pair,
                &signing_bytes(RECEIPT_DOMAIN, &release)?,
            )?;
            let bytes = json::to_vec(&Receipt { release, publisher })?;
            if bytes.len() > RECEIPT_LIMIT {
                return Err(eyre!("Inrou release receipt exceeds its size limit"));
            }
            self.directory
                .write_atomic(&self.name, &bytes, iroha_fs::PublishMode::CreateNew)?;
            Ok(())
        };
        write().wrap_err_with(|| format!(
            "transaction `{tx}` was submitted but saving the Inrou release receipt failed. Check status before retrying"
        ))
    }

    fn load(self) -> Result<Release> {
        let bytes = self.directory.read(&self.name, RECEIPT_LIMIT)?;
        let receipt: Receipt = json::from_slice(&bytes)?;
        if json::to_vec(&receipt)? != *bytes {
            return Err(eyre!("Inrou release receipt is not canonical"));
        }
        let Receipt { release, publisher } = receipt;
        let config = soracloud_submission_config()?;
        release.submission.validate()?;
        if release.schema_version != 1
            || release.network_id != config.network_id.to_string()
            || release.submission.authority != config.account
            || publisher.signer != *config.key_pair.public_key()
            || release.services.is_empty()
            || (release.app.is_none() && release.services.len() != 1)
        {
            return Err(eyre!(
                "unexpected Inrou release receipt version, network, publisher or targets"
            ));
        }
        publisher
            .signature
            .verify(
                config.key_pair.public_key(),
                &signing_bytes(RECEIPT_DOMAIN, &release)?,
            )
            .wrap_err("invalid Inrou release receipt signature")?;
        Ok(release)
    }
}

/// Save the receipt of a submitted mutation before any follow-up read can fail.
///
/// A transaction whose confirmation timed out may still commit. Its receipt is saved too, so
/// `soracloud wait` can find the result without a second submission.
pub(super) fn save_receipt(
    receipt: Option<ReceiptOutput>,
    submitted: Result<(String, json::Value)>,
    app: Option<&SoraAppInfraManifestV1>,
    services: &[ExpectedInrouRevision],
) -> Result<(String, json::Value)> {
    let Some(receipt) = receipt else {
        return submitted;
    };
    match submitted {
        Ok((endpoint, payload)) => {
            receipt.save(&payload, app, services.to_vec())?;
            Ok((endpoint, payload))
        }
        Err(error) => {
            let Some(unconfirmed) = error.downcast_ref::<UnconfirmedSubmission>() else {
                return Err(error);
            };
            let next = match receipt.save(&unconfirmed.payload, app, services.to_vec()) {
                Ok(()) => {
                    "The receipt was saved. Run soracloud wait with it, and do not submit the release again until that shows the result".to_owned()
                }
                Err(save) => format!(
                    "Saving the receipt failed too: {save:#}. Check status before retrying"
                ),
            };
            Err(error.wrap_err(next))
        }
    }
}

/// Arguments for the read-only `soracloud wait` command.
#[derive(Debug, clap::Args)]
pub struct WaitArgs {
    /// Absolute path to the owner-only release receipt saved by --receipt-out.
    #[arg(long, value_name = "PATH")]
    receipt: PathBuf,
    /// Torii base URL for authenticated status reads.
    #[arg(long, value_name = "URL")]
    torii_url: String,
    /// Optional API token sent as `x-api-token`. Prefer --api-token-file, because
    /// local users can read command arguments.
    #[arg(long, value_name = "TOKEN")]
    api_token: Option<String>,
    /// Read x-api-token from a private file of at most 65536 bytes.
    /// Supply visible ASCII without spaces and at most one final LF.
    #[arg(long, value_name = "PATH", conflicts_with = "api_token")]
    api_token_file: Option<PathBuf>,
    /// Total polling deadline in seconds, including all status requests (1 to 3600).
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=3600))]
    timeout_secs: u64,
}

#[derive(Debug, JsonSerialize)]
struct ServiceObservation {
    service_name: String,
    revision_confirmed: bool,
    desired_replicas: u16,
    healthy_replicas: Option<u16>,
    missing_replicas: Option<u16>,
    /// Lease state at the last read. An inactive lease keeps every replica stopped.
    lease_status: Option<SoraServiceLeaseStatusV1>,
    remaining_runtime_balance: Option<Quantity>,
    /// Every desired replica slot at the last read, with its state, the reason why it does
    /// not serve and the egress it has left.
    slots: Vec<InrouSlotReadiness>,
    /// Process generation of a later release or rollback that the service runs instead.
    replaced_by_generation: Option<u64>,
    /// Torii's reason for leaving the service out of its status.
    status_error: Option<String>,
}

#[derive(Debug, JsonSerialize)]
pub(super) struct WaitOutput {
    release: Release,
    app_revision_confirmed: Option<bool>,
    services: Vec<ServiceObservation>,
    ready: bool,
    timed_out: bool,
    /// State of the submitted transaction on the network, read until its release is visible.
    /// `Rejected` and `Expired` end the wait: that transaction can no longer commit.
    transaction_state: Option<String>,
    /// The release committed, but a later change replaced it, so it can no longer become ready.
    replaced: bool,
    /// The last failed status read, present only when the wait timed out after one.
    last_read_error: Option<String>,
}

/// One status read: its decoded body, or the reason to read again before the deadline.
type StatusRead = std::result::Result<json::Value, String>;

impl WaitOutput {
    /// The final state of a transaction that will never commit.
    fn refusal(&self) -> Option<&str> {
        self.transaction_state
            .as_deref()
            .filter(|state| matches!(*state, "Rejected" | "Expired"))
    }

    fn observe(
        &mut self,
        snapshot: Option<&NetworkControlPlaneSnapshotV1>,
        app_confirmed: Option<bool>,
    ) -> Result<()> {
        self.app_revision_confirmed = app_confirmed;
        self.services.clear();
        self.ready = app_confirmed != Some(false);
        for target in &self.release.services {
            let mut entries = snapshot
                .into_iter()
                .flat_map(|state| &state.services)
                .filter(|entry| entry.service_name == target.service_name);
            let current = entries.next();
            let replaced_by_generation = current
                .and_then(|entry| entry.latest_revision.as_ref())
                .and_then(|revision| target.replaced_by(revision));
            // Before the release commits, status still describes the previous revision.
            let entry = current.filter(|entry| {
                entry
                    .inrou_readiness
                    .as_ref()
                    .is_some_and(|report| target.matches(report))
            });
            let report = entry.and_then(|entry| entry.inrou_readiness.as_ref());
            let lease = entry.and_then(|entry| entry.service_lease.as_ref());
            if entries.next().is_some() {
                return Err(eyre!(
                    "ambiguous Soracloud service status for `{}`",
                    target.service_name
                ));
            }
            self.ready &= report.is_some_and(|report| report.ready);
            self.services.push(ServiceObservation {
                service_name: target.service_name.clone(),
                revision_confirmed: report.is_some(),
                desired_replicas: target.desired_replicas,
                healthy_replicas: report.map(|report| report.healthy_replicas),
                missing_replicas: report
                    .map(|report| target.desired_replicas - report.healthy_replicas),
                lease_status: lease.map(|lease| lease.effective_status),
                remaining_runtime_balance: lease
                    .map(|lease| lease.remaining_runtime_balance.clone()),
                slots: report.map_or_else(Vec::new, |report| report.slots.clone()),
                replaced_by_generation,
                status_error: snapshot
                    .into_iter()
                    .flat_map(|state| &state.service_errors)
                    .find(|error| error.service_name == target.service_name)
                    .map(|error| error.error.clone()),
            });
        }
        Ok(())
    }
}

impl WaitArgs {
    /// Read one status page. A node that restarts, sheds load or fails internally is
    /// read again. Any other refusal would repeat for every read, so it is an error.
    fn read(endpoint: reqwest::Url, token: Option<&str>, deadline: Instant) -> Result<StatusRead> {
        let context = "Torii Soracloud readiness status";
        // A read may start with no time left, but its request still has a finite timeout.
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        let (_, status, content_type, body) =
            match send_torii_soracloud_authenticated_get(endpoint, token, remaining, context) {
                Err(error)
                    if error
                        .downcast_ref::<reqwest::Error>()
                        .is_some_and(|error| !error.is_builder()) =>
                {
                    return Ok(Err(format!("{error:#}")));
                }
                result => result?,
            };
        let decoded =
            decode_exact_torii_json_success(status, content_type.as_ref(), &body, context);
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            return Ok(decoded.map_err(|error| format!("{error:#}")));
        }
        decoded.map(Ok)
    }

    /// Read the pages that one observation needs and record it.
    fn observe(
        output: &mut WaitOutput,
        base: &reqwest::Url,
        token: Option<&str>,
        deadline: Instant,
    ) -> Result<std::result::Result<(), String>> {
        let status = match Self::read(base.join("v1/soracloud/status")?, token, deadline)? {
            Ok(status) => status,
            Err(reason) => return Ok(Err(reason)),
        };
        let (_, snapshot) = decode_network_control_plane_snapshot(&status)?;
        let app_confirmed = if let Some(expected) = &output.release.app {
            let apps = match Self::read(base.join("v1/soracloud/apps/status")?, token, deadline)? {
                Ok(apps) => decode_app_infra_status(&apps)?,
                Err(reason) => return Ok(Err(reason)),
            };
            // The app decoder already rejects duplicate names and verifies manifest hashes.
            Some(apps.apps.iter().any(|app| {
                app.app_name == expected.app_name
                    && (app.current_manifest_hash, &app.current_app_version)
                        == (expected.manifest_hash, &expected.app_version)
            }))
        } else {
            None
        };
        output.observe(Some(&snapshot), app_confirmed)?;
        if output.app_revision_confirmed != Some(false)
            && output
                .services
                .iter()
                .all(|service| service.revision_confirmed)
        {
            return Ok(Ok(()));
        }
        Ok(Self::read_transaction_state(output, base, deadline)
            .map_err(|error| format!("read the state of the transaction: {error:#}")))
    }

    /// Ask the network what became of the transaction while its release is not visible.
    fn read_transaction_state(
        output: &mut WaitOutput,
        base: &reqwest::Url,
        deadline: Instant,
    ) -> Result<()> {
        let config = soracloud_submission_config()?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let client =
            soracloud_transaction_client(&config, base.as_str(), remaining.as_secs().min(10))?;
        let hash = output.release.submission.submitted_tx_hash;
        let status = client
            .client()
            .get_transaction_status_response_global(HashOf::from_untyped_unchecked(hash))?;
        if let Some(status) = status {
            // Only the committed state is final. One node's queue can reject and still see a commit.
            let refused = matches!(status.status.kind.as_str(), "Rejected" | "Expired");
            let committed = status.status.kind == "Applied"
                && (status.scope.as_str(), status.resolved_from.as_str()) == ("global", "state");
            if !refused || soracloud_status_is_final_failure(&status) {
                output.transaction_state = Some(status.status.kind);
            }
            // The generation of a service only grows. Without the commit, the later revision
            // could also be the change that made this transaction fail.
            output.replaced = committed
                && output
                    .services
                    .iter()
                    .any(|service| service.replaced_by_generation.is_some());
        }
        Ok(())
    }

    pub(super) fn execute(self) -> Result<WaitOutput> {
        let release = ReceiptOutput::open(&self.receipt)?.load()?;
        let base = reqwest::Url::parse(&self.torii_url).wrap_err("invalid --torii-url")?;
        with_api_token(
            self.api_token.as_deref(),
            self.api_token_file.as_deref(),
            |token| {
                Self::poll(
                    release,
                    &base,
                    token,
                    Duration::from_secs(self.timeout_secs),
                )
            },
        )
    }

    fn poll(
        release: Release,
        base: &reqwest::Url,
        token: Option<&str>,
        timeout: Duration,
    ) -> Result<WaitOutput> {
        let deadline = Instant::now() + timeout;
        let mut output = WaitOutput {
            release,
            app_revision_confirmed: None,
            services: Vec::new(),
            ready: false,
            timed_out: false,
            transaction_state: None,
            replaced: false,
            last_read_error: None,
        };
        output.observe(None, output.release.app.as_ref().map(|_| false))?;
        loop {
            match Self::observe(&mut output, base, token, deadline)? {
                Ok(()) => {
                    output.last_read_error = None;
                    if output.ready && Instant::now() < deadline {
                        return Ok(output);
                    }
                    if output.refusal().is_some() || output.replaced {
                        output.ready = false;
                        return Ok(output);
                    }
                }
                Err(reason) => {
                    // The deadline itself ends the last read. Keep the earlier cause.
                    if output.last_read_error.is_none() || Instant::now() < deadline {
                        output.last_read_error = Some(token.map_or_else(
                            || reason.clone(),
                            |token| redact_token_text(&reason, token),
                        ));
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                output.ready = false;
                output.timed_out = true;
                return Ok(output);
            }
            std::thread::sleep(Duration::from_millis(500).min(remaining));
        }
    }

    pub(super) fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let output = self.execute()?;
        context.print_data(&output)?;
        if let Some(state) = output.refusal() {
            return Err(eyre!(
                "transaction `{}` is {state}, so this release never took effect. Run the original command again with a new --receipt-out file",
                output.release.submission.submitted_tx_hash
            ));
        }
        if output.replaced {
            return Err(eyre!(
                "transaction `{}` committed, and a later change replaced its release. That release can no longer become ready. Use the receipt of the later change, or check service status",
                output.release.submission.submitted_tx_hash
            ));
        }
        if output.timed_out {
            let cause = output
                .last_read_error
                .as_ref()
                .map_or_else(String::new, |reason| {
                    format!(". The last status read failed: {reason}")
                });
            return Err(eyre!(
                "timed out waiting for Inrou readiness for transaction `{}`. Retry soracloud wait with the same receipt{cause}",
                output.release.submission.submitted_tx_hash
            ));
        }
        Ok(())
    }
}
