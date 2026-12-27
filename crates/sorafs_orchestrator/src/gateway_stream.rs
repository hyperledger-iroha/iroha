//! Consuming gateway retrieval into a caller-owned, bounded disk spool.
use super::*;
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    sync::Weak,
};

fn spool_error(error: impl std::fmt::Display) -> GatewayOrchestratorError {
    GatewayOrchestratorError::CarBuild(format!("payload spool: {error}"))
}

/// A spool that can be read only while its retrieval still runs.
struct LiveSpool<'a, W> {
    spool: &'a mut W,
    deadline: tokio::time::Instant,
    caller: Weak<()>,
}

impl<W> LiveSpool<'_, W> {
    fn ensure_live(&self) -> io::Result<()> {
        if self.caller.strong_count() == 0 || tokio::time::Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the retrieval ended during its verification",
            ));
        }
        Ok(())
    }
}

impl<W: Read> Read for LiveSpool<'_, W> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.ensure_live()?;
        self.spool.read(output)
    }
}

impl<W: Seek> Seek for LiveSpool<'_, W> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.ensure_live()?;
        self.spool.seek(position)
    }
}

/// Verify the complete spool on a blocking thread. The work ends with `deadline`, and also when
/// the caller drops this future.
async fn verify_spool<W: Read + Seek + Send + 'static>(
    plan: CarBuildPlan,
    mut spool: W,
    manifest: GatewayFetchedManifest,
    deadline: tokio::time::Instant,
) -> Result<(GatewayCarVerification, W), GatewayOrchestratorError> {
    let caller = Arc::new(());
    let waiting = Arc::downgrade(&caller);
    let verified = tokio::task::spawn_blocking(move || {
        let mut reader = LiveSpool {
            spool: &mut spool,
            deadline,
            caller: waiting,
        };
        let result = verify_reader_against_manifest(
            &plan,
            &mut reader,
            ManifestVerificationContext::from(&manifest),
        );
        (result, spool)
    })
    .await;
    drop(caller);
    if tokio::time::Instant::now() >= deadline {
        return Err(
            OrchestratorError::from(multi_fetch::MultiSourceError::DeadlineExceeded).into(),
        );
    }
    let (result, spool) = verified.map_err(spool_error)?;
    Ok((result?, spool))
}

/// Retrieve and verify an object into an initially empty seekable writer.
///
/// The caller owns publication and cleanup: supply a private temporary file and publish it only
/// after this function returns successfully. Configured payload size is admitted before payload
/// requests. The scheduler consumes chunks in order and bounds the sum of reserved requests and
/// completed responses. Final native verification makes bounded passes over the spool, without a
/// complete payload or CAR copy. It runs on a blocking thread and counts toward the session
/// deadline. The writer is returned at offset zero only after verification.
/// A strict SoraNet request is rejected before any gateway lookup, including the manifest.
/// [`crate::soranet::circuit::fetch_private`] provides a separate, bounded read path
/// for pinned public content over admitted streams.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_via_gateway_to_writer<W: Read + Write + Seek + Send + 'static>(
    mut config: OrchestratorConfig,
    plan: &CarBuildPlan,
    gateway_config: GatewayFetchConfig,
    providers: impl IntoIterator<Item = GatewayProviderInput>,
    telemetry: Option<&TelemetrySnapshot>,
    max_peers: Option<usize>,
    mut writer: W,
) -> Result<(StreamFetchSession, W), GatewayOrchestratorError> {
    config.compliance.extend_manifest_opt_out(
        &gateway_config.manifest_id_hex,
        plan.payload_digest.as_bytes(),
    );
    config.admit_fetch_transport(plan)?;
    bounded_fetch_options(&config.fetch)?;
    let started = tokio::time::Instant::now();
    let timeout = config.fetch.session_timeout;
    let deadline = started
        .checked_add(timeout)
        .ok_or_else(|| spool_error("invalid deadline"))?;
    if writer.seek(SeekFrom::End(0)).map_err(spool_error)? != 0 {
        return Err(spool_error("writer must be empty"));
    }
    writer.rewind().map_err(spool_error)?;
    let (context, mut orchestrator, scoreboard) = prepare_gateway_fetch(
        config,
        plan,
        || open_gateway_context(gateway_config, providers, deadline),
        telemetry,
        max_peers,
    )
    .await?;
    let manifest = tokio::time::timeout_at(deadline, context.fetch_manifest())
        .await
        .map_err(|_| OrchestratorError::from(multi_fetch::MultiSourceError::DeadlineExceeded))??;
    validate_gateway_manifest_context(plan, &ManifestVerificationContext::from(&manifest))?;
    orchestrator.config.fetch.session_timeout =
        deadline.saturating_duration_since(tokio::time::Instant::now());
    if orchestrator.config.fetch.session_timeout.is_zero() {
        return Err(
            OrchestratorError::from(multi_fetch::MultiSourceError::DeadlineExceeded).into(),
        );
    }
    let shared = Arc::new(Mutex::new(writer));
    let sink = Arc::clone(&shared);
    let fetcher = context.fetcher();
    let mut session = orchestrator
        .fetch_with_scoreboard_and_observer(
            plan,
            &scoreboard,
            fetcher.as_closure(),
            move |delivery: multi_fetch::ChunkDelivery<'_>| {
                sink.lock()
                    .map_err(|_| multi_fetch::ObserverError::new("payload spool mutex poisoned"))?
                    .write_all(delivery.bytes)
                    .map_err(|error| multi_fetch::ObserverError::new(error.to_string()))
            },
        )
        .await?;
    let mut writer = Arc::try_unwrap(shared)
        .map_err(|_| spool_error("sink retained after fetch"))?
        .into_inner()
        .map_err(|_| spool_error("payload spool mutex poisoned"))?;
    writer.flush().map_err(spool_error)?;
    let (verification, writer) = verify_spool(plan.clone(), writer, manifest, deadline).await?;
    session.car_verification = Some(verification);
    Ok((session, writer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway_config() -> GatewayFetchConfig {
        GatewayFetchConfig {
            manifest_id_hex: "ab".repeat(32),
            chunker_handle: "sorafs.sf1@1.0.0".into(),
            manifest_envelope_b64: None,
            client_id: None,
            expected_manifest_cid_hex: None,
            blinded_cid_b64: None,
            salt_epoch: None,
            expected_cache_version: None,
        }
    }

    #[test]
    fn verification_stops_reading_at_the_deadline_or_without_a_caller() {
        let hour = std::time::Duration::from_secs(3_600);
        let caller = Arc::new(());
        let mut bytes = io::Cursor::new(vec![7_u8; 4]);
        let mut spool = LiveSpool {
            spool: &mut bytes,
            deadline: tokio::time::Instant::now() + hour,
            caller: Arc::downgrade(&caller),
        };
        let mut byte = [0_u8; 1];
        assert_eq!(spool.read(&mut byte).unwrap(), 1);
        assert_eq!(spool.seek(SeekFrom::Start(0)).unwrap(), 0);
        spool.deadline = tokio::time::Instant::now();
        assert_eq!(
            spool.read(&mut byte).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        spool.deadline += hour;
        assert_eq!(spool.read(&mut byte).unwrap(), 1);
        drop(caller);
        assert!(spool.read(&mut byte).is_err());
        assert!(spool.seek(SeekFrom::Start(0)).is_err());
    }

    #[tokio::test]
    async fn strict_streaming_and_eager_fetch_reject_before_provider_lookup() {
        let plan = CarBuildPlan::single_file(b"strict").unwrap();
        let config = OrchestratorConfig::default().with_write_mode(WriteModeHint::UploadPqOnly);
        let providers = || {
            std::iter::from_fn(|| -> Option<GatewayProviderInput> {
                panic!("provider lookup must follow strict admission")
            })
        };
        let eager = fetch_via_gateway(
            config.clone(),
            &plan,
            gateway_config(),
            providers(),
            None,
            None,
        )
        .await
        .unwrap_err();
        let streamed = fetch_via_gateway_to_writer(
            config,
            &plan,
            gateway_config(),
            providers(),
            None,
            None,
            std::io::Cursor::new(vec![1_u8]),
        )
        .await
        .unwrap_err();
        for error in [eager, streamed] {
            assert!(matches!(
                error,
                GatewayOrchestratorError::Orchestrator(OrchestratorError::EstablishedRouteRequired)
            ));
        }
    }

    #[tokio::test]
    async fn opening_the_gateway_keeps_every_refusal_of_a_wrong_request() {
        let provider = || GatewayProviderInput {
            name: "one".into(),
            provider_id_hex: "11".repeat(32),
            gateway_public_key_hex: "22".repeat(32),
            base_url: "http://gateway.example/".into(),
            stream_token_b64: String::new(),
            privacy_events_url: None,
        };
        let soon = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        for (providers, expected) in [
            (vec![provider()], "URL must use HTTPS"),
            (
                vec![provider(); MAX_GATEWAY_PROVIDERS + 5],
                "too many gateway providers",
            ),
            (Vec::new(), "at least one gateway provider"),
        ] {
            let error = open_gateway_context(gateway_config(), providers, soon)
                .await
                .unwrap_err();
            assert!(matches!(error, GatewayOrchestratorError::Build(_)));
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[tokio::test]
    async fn spool_admission_rejects_nonempty_writer_and_cleans_it_up() {
        let plan = CarBuildPlan::single_file(b"payload").unwrap();
        let mut spool = tempfile::NamedTempFile::new().unwrap();
        let temporary_path = spool.path().to_owned();
        spool.write_all(b"existing bytes").unwrap();
        let error = fetch_via_gateway_to_writer(
            OrchestratorConfig::default(),
            &plan,
            gateway_config(),
            [],
            None,
            None,
            spool,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("writer must be empty"));
        assert!(!temporary_path.exists());
    }

    #[tokio::test]
    async fn object_and_metadata_admission_precede_provider_selection_and_clean_spool() {
        let plan = CarBuildPlan::single_file(b"payload").unwrap();
        for metadata_limit in [false, true] {
            let mut config = OrchestratorConfig::default();
            if metadata_limit {
                config.fetch.max_metadata_entries = 1;
            } else {
                config.fetch.max_payload_bytes = 1;
            }
            let spool = tempfile::NamedTempFile::new().unwrap();
            let temporary_path = spool.path().to_owned();
            let error =
                fetch_via_gateway_to_writer(config, &plan, gateway_config(), [], None, None, spool)
                    .await
                    .unwrap_err();
            assert!(error.to_string().contains(if metadata_limit {
                "metadata inventory"
            } else {
                "object limit"
            }));
            assert!(!temporary_path.exists());
        }
    }
}
