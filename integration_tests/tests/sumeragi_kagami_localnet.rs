//! Kagami localnet bootstrap coverage for permissioned Sumeragi.
use eyre::{Result, WrapErr, ensure, eyre};
use integration_tests::{kagami::resolve_kagami_bin, process as test_process, sandbox};
use iroha::{
    blocking::Client,
    config::{Config, LoadPath},
    crypto::{ExposedPrivateKey, KeyPair},
    data_model::{Level, isi::Log},
};
use iroha_fs::ProcessStdio as Stdio;
use iroha_test_network::{
    Program, ResolvedChild, ResolvedProgram, fslock_ports::AllocatedPortBlock,
    init_instruction_registry, read_on_dedicated_thread, repo_root,
};
use std::{
    any::Any,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::time::sleep;
use zeroize::Zeroizing;
const LOCALNET_PEERS: u16 = 4;
// The debug generator executes genesis and validates all four peer configs.
// Budget that work separately from each live-network readiness check.
const GENERATION_TIMEOUT: Duration = Duration::from_mins(10);
const READY_TIMEOUT: Duration = Duration::from_secs(180);
const READY_POLL: Duration = Duration::from_millis(200);
const LOCALNET_BLOCK_CADENCE_MS: u64 = 2_000;
const LOG_TAIL_LINES: usize = 80;

// A cold Kagami build can take longer than the network permit deadline.
// Only reserve a network slot once both programs have resolved.
fn reserve_localnet<P, G>(
    daemon: impl FnOnce() -> Result<P>,
    generator: impl FnOnce() -> Result<P>,
    reserve: impl FnOnce() -> G,
) -> Result<(P, P, G)> {
    let daemon = daemon().wrap_err("resolve iroha3d binary")?;
    let generator = generator().wrap_err("resolve kagami binary")?;
    Ok((daemon, generator, reserve()))
}

#[test]
fn localnet_reserves_a_slot_only_after_both_programs_resolve() {
    use std::cell::RefCell;

    for missing in [Some("iroha3d"), Some("kagami"), None] {
        let calls = RefCell::new(Vec::new());
        let resolve = |name: &'static str| -> Result<&'static str> {
            calls.borrow_mut().push(name);
            ensure!(missing != Some(name), "missing {name}");
            Ok(name)
        };
        let result = reserve_localnet(
            || resolve("iroha3d"),
            || resolve("kagami"),
            || calls.borrow_mut().push("permit"),
        );
        assert_eq!(result.is_err(), missing.is_some());
        let expected: &[&str] = match missing {
            Some("iroha3d") => &["iroha3d"],
            Some(_) => &["iroha3d", "kagami"],
            None => &["iroha3d", "kagami", "permit"],
        };
        assert_eq!(calls.into_inner().as_slice(), expected);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kagami_localnet_bootstrap_produces_blocks() -> Result<()> {
    init_instruction_registry();
    let temp_dir = localnet_tempdir()?;
    let out_dir = temp_dir.path().join("localnet");
    let result: Result<()> = async {
        let (irohad_bin, kagami_bin, _guard) = reserve_localnet(
            || Program::Irohad.resolve(),
            resolve_kagami_bin,
            sandbox::serial_guard,
        )?;
        let Some((api_ports, p2p_ports)) = localnet_ports(|| alloc_port_block(LOCALNET_PEERS))?
        else {
            return Ok(());
        };
        let base_api_port = api_ports.base();
        let base_p2p_port = p2p_ports.base();
        generate_localnet(&kagami_bin, &out_dir, base_api_port, base_p2p_port)?;
        let mut localnet = KagamiLocalnet::start(
            &out_dir,
            &irohad_bin,
            LOCALNET_PEERS,
            (api_ports, p2p_ports),
        )?;
        let client = load_localnet_client(&out_dir)?;
        // Keep the first applied status as the baseline. A second read can
        // lose the State publication race before the submission even starts.
        let baseline = wait_for_blocks_non_empty(
            1,
            READY_TIMEOUT,
            || async { client.client().status().get().await },
            || localnet.unexpected_exit_report(),
        )
        .await?
        .blocks_non_empty;
        let submit_client = client.clone();
        read_on_dedicated_thread(move || {
            submit_client.submit(
                Log::new(Level::INFO, "kagami localnet smoke".to_string()),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
        })
        .await?;
        let status = wait_for_blocks_non_empty(
            baseline.saturating_add(1),
            READY_TIMEOUT,
            || async { client.client().status().get().await },
            || localnet.unexpected_exit_report(),
        )
        .await?;
        ensure!(
            status.blocks_non_empty >= baseline.saturating_add(1),
            "expected non-empty block in kagami localnet (baseline={baseline}, current={})",
            status.blocks_non_empty
        );
        wait_for_validator_count_and_reducer(&client, u64::from(LOCALNET_PEERS), READY_TIMEOUT)
            .await?;
        Ok(())
    }
    .await;
    if let Err(err) = result {
        if std::env::var_os("IROHA_KAGAMI_LOCALNET_KEEP").is_some() {
            eprintln!(
                "keeping kagami localnet artifacts at {}",
                temp_dir.path().display()
            );
            let _ = temp_dir.keep();
        }
        return Err(err);
    }
    Ok(())
}
// Only a denial while reserving the ports can be a developer sandbox skip.
// Permission errors during config generation, startup or submission must fail.
fn localnet_ports<T>(mut allocate: impl FnMut() -> Result<T>) -> Result<Option<(T, T)>> {
    let ports = allocate().and_then(|api| allocate().map(|p2p| (api, p2p)));
    match ports {
        Ok(pair) => Ok(Some(pair)),
        Err(err) => {
            let Some(reason) = sandbox::sandbox_reason(&err) else {
                return Err(err);
            };
            let context = "kagami_localnet_bootstrap_produces_blocks";
            sandbox::enforce_network_start_requirement::<(T, T)>(None, context)
                .wrap_err_with(|| format!("{context}: {reason}"))
                .inspect(|_| eprintln!("sandbox denied localnet port reservation ({reason})"))
        }
    }
}

#[test]
fn localnet_ports_require_both_reservations_and_respect_network_policy() {
    let mut count = 0;
    let reserved = localnet_ports(|| {
        count += 1;
        Ok(count)
    });
    assert_eq!(reserved.unwrap(), Some((1, 2)));
    let error = localnet_ports::<()>(|| Err(eyre!("no free ports"))).unwrap_err();
    assert_eq!(error.to_string(), "no free ports");
    let mut calls = 0;
    let denied = localnet_ports(|| {
        calls += 1;
        ensure!(calls == 1, "permission denied on second reservation");
        Ok(calls)
    });
    assert_eq!(calls, 2);
    if sandbox::enforce_network_start_requirement::<()>(None, "test").is_ok() {
        assert_eq!(denied.unwrap(), None);
    } else {
        let message = format!("{:#}", denied.unwrap_err());
        assert!(message.contains("permission denied on second reservation"));
        assert!(message.contains(sandbox::REQUIRE_NETWORK_ENV));
    }
}

fn alloc_port_block(count: u16) -> Result<AllocatedPortBlock> {
    std::panic::catch_unwind(|| AllocatedPortBlock::new(count))
        .map_err(|panic| eyre!(panic_message(&panic)))
}
fn panic_message(panic: &Box<dyn Any + Send>) -> String {
    let panic = panic.as_ref();
    panic.downcast_ref::<&str>().map_or_else(
        || {
            panic
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "port allocation panicked".to_string())
        },
        |message| (*message).to_string(),
    )
}
struct KagamiLocalnet {
    dir: PathBuf,
    children: Vec<ResolvedChild>,
    _port_reservations: (AllocatedPortBlock, AllocatedPortBlock),
}
impl KagamiLocalnet {
    fn start(
        out_dir: &Path,
        irohad_bin: &ResolvedProgram,
        peers: u16,
        port_reservations: (AllocatedPortBlock, AllocatedPortBlock),
    ) -> Result<Self> {
        let mut children = Vec::with_capacity(peers as usize);
        for idx in 0..peers {
            let config_path = out_dir.join(format!("peer{idx}.toml"));
            let log_path = out_dir.join(format!("peer{idx}.log"));
            let log_file = fs::File::create(&log_path)
                .wrap_err_with(|| format!("create log file {}", log_path.display()))?;
            let log_file_err = log_file
                .try_clone()
                .wrap_err_with(|| format!("clone log file {}", log_path.display()))?;
            let mut cmd = irohad_bin.command()?;
            cmd.arg("--config").arg(&config_path);
            // Every validator of a fresh chain anchors its key with a first safety record.
            cmd.arg("--sumeragi-assert-fresh-key");
            cmd.current_dir(out_dir);
            // Kagami configures snapshots outside Kura. Keep its fresh Kura root
            // pristine so startup can establish the configured-catalog baseline.
            cmd.env_remove("SNAPSHOT_STORE_DIR");
            if std::env::var_os("RUST_LOG").is_none() {
                cmd.env("RUST_LOG", "info");
            }
            cmd.stdout(Stdio::from(log_file))
                .stderr(Stdio::from(log_file_err))
                .kill_on_drop(true);
            let child = cmd
                .spawn()
                .wrap_err_with(|| format!("spawn iroha3d for peer {idx}"))?;
            children.push(child);
        }
        Ok(Self {
            dir: out_dir.to_path_buf(),
            children,
            _port_reservations: port_reservations,
        })
    }
    fn unexpected_exit_report(&mut self) -> Result<Option<String>> {
        for (idx, child) in self.children.iter_mut().enumerate() {
            let Some(status) = child
                .try_wait()
                .wrap_err_with(|| format!("poll irohad peer {idx}"))?
            else {
                continue;
            };
            let log_path = self.dir.join(format!("peer{idx}.log"));
            let tail = log_tail(&log_path, LOG_TAIL_LINES);
            return Ok(Some(format!(
                "irohad peer {idx} exited before localnet became ready: status={status}; log tail from {}:\n{tail}",
                log_path.display()
            )));
        }
        Ok(None)
    }
}
impl Drop for KagamiLocalnet {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        if cfg!(unix) {
            let script = self.dir.join("stop.sh");
            if script.exists()
                && let Ok(mut command) = iroha_test_network::development_process_command("bash")
            {
                command.arg(script).current_dir(&self.dir);
                let _ = test_process::output_with_timeout(command, test_process::process_timeout());
            }
        }
    }
}
fn localnet_tempdir() -> Result<TempDir> {
    let root = repo_root().join("target").join("kagami-localnet");
    fs::create_dir_all(&root)
        .wrap_err_with(|| format!("create localnet temp root {}", root.display()))?;
    tempfile::tempdir_in(&root).wrap_err("create localnet temp dir")
}
fn generate_localnet(
    kagami_bin: &ResolvedProgram,
    out_dir: &Path,
    base_api_port: u16,
    base_p2p_port: u16,
) -> Result<()> {
    let peers = LOCALNET_PEERS.to_string();
    let api_port = base_api_port.to_string();
    let p2p_port = base_p2p_port.to_string();
    let block_cadence = LOCALNET_BLOCK_CADENCE_MS.to_string();
    let out_dir = out_dir.to_string_lossy().to_string();
    let mut command = kagami_bin.command()?;
    command
        .arg("localnet")
        .arg("generate")
        .arg("--peers")
        .arg(peers)
        .arg("--seed")
        .arg("kagami-localnet")
        .arg("--consensus-mode")
        .arg("permissioned")
        .arg("--bind-host")
        .arg("127.0.0.1")
        .arg("--public-host")
        .arg("127.0.0.1")
        .arg("--base-api-port")
        .arg(api_port)
        .arg("--base-p2p-port")
        .arg(p2p_port)
        .arg("--block-cadence-ms")
        .arg(block_cadence)
        .arg("--out-dir")
        .arg(out_dir);
    let timeout = integration_tests::timeouts::read_env_duration(
        test_process::PROCESS_TIMEOUT_ENV,
        GENERATION_TIMEOUT,
    );
    let output =
        test_process::output_with_timeout(command, timeout).wrap_err("run kagami localnet")?;
    ensure!(
        output.status.success(),
        "kagami localnet failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
fn load_localnet_client(out_dir: &Path) -> Result<Client> {
    let client_path = out_dir.join("client.toml");
    let mut config = Config::load(LoadPath::Explicit(client_path.clone())).map_err(|err| {
        eyre!(
            "load localnet client config {}: {err:?}",
            client_path.display()
        )
    })?;
    config.transaction_status_timeout = READY_TIMEOUT;
    let operator = load_localnet_operator_key(&out_dir.join("runtime/operator-signer.key"))?;
    ensure!(
        operator.public_key() != config.key_pair.public_key(),
        "Kagami's operator signer must remain separate from its funded account signer"
    );
    let mut builder = iroha::client::Client::builder(config);
    builder.operator_key_pair = Some(operator);
    Client::from_client(builder.build()?)
}
fn load_localnet_operator_key(path: &Path) -> Result<KeyPair> {
    let bytes = iroha_fs::read_private(path, 4_096)
        .wrap_err("read generated private localnet operator sidecar")?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| eyre!("localnet operator sidecar is not UTF-8"))?;
    let literal = text
        .strip_suffix('\n')
        .ok_or_else(|| eyre!("localnet operator sidecar must end with one newline"))?;
    let exposed: ExposedPrivateKey = literal
        .parse()
        .map_err(|_| eyre!("localnet operator sidecar contains an invalid private key"))?;
    let canonical = Zeroizing::new(
        exposed
            .try_to_multihash_string()
            .map_err(|_| eyre!("localnet operator key cannot be encoded canonically"))?,
    );
    ensure!(
        canonical.as_str() == literal,
        "localnet operator sidecar is not canonical"
    );
    KeyPair::from_private_key(exposed.0)
        .map_err(|_| eyre!("localnet operator key cannot derive its public identity"))
}
#[test]
fn localnet_operator_key_uses_canonical_private_sidecar() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let private_path = directory.path().join("private");
    let custody = iroha_fs::PrivateDirectory::open_or_create(&private_path)?;
    let key = KeyPair::try_from_seed(vec![19; 32], iroha::crypto::Algorithm::Ed25519)?;
    let literal =
        Zeroizing::new(ExposedPrivateKey(key.private_key().clone()).try_to_multihash_string()?);
    let canonical = Zeroizing::new(format!("{}\n", literal.as_str()));
    let path = private_path.join("operator-signer.key");
    custody.write_atomic(
        "operator-signer.key",
        canonical.as_bytes(),
        iroha_fs::PublishMode::CreateNew,
    )?;
    assert_eq!(
        load_localnet_operator_key(&path)?.public_key(),
        key.public_key()
    );
    for invalid in [
        Zeroizing::new(literal.to_string()),
        Zeroizing::new(format!("{}\n\n", literal.as_str())),
        Zeroizing::new("invalid-key\n".to_owned()),
        Zeroizing::new("x".repeat(4_097)),
    ] {
        custody.write_atomic(
            "operator-signer.key",
            invalid.as_bytes(),
            iroha_fs::PublishMode::Replace,
        )?;
        assert!(load_localnet_operator_key(&path).is_err());
    }
    Ok(())
}
fn log_tail(path: &Path, lines: usize) -> String {
    match fs::read_to_string(path) {
        Ok(contents) => {
            let mut tail = contents.lines().rev().take(lines).collect::<Vec<_>>();
            tail.reverse();
            tail.join("\n")
        }
        Err(err) => format!("failed to read log {}: {err}", path.display()),
    }
}
// The first non-empty block is genesis. Only that phase may see a listener
// that has yet to bind. Both phases can race a State publication. Retry only
// classified status reads, always within the original deadline.
async fn wait_for_blocks_non_empty<Fut>(
    target: u64,
    timeout: Duration,
    mut read: impl FnMut() -> Fut,
    mut unexpected_exit: impl FnMut() -> Result<Option<String>>,
) -> Result<iroha_torii_shared::status::Status>
where
    Fut: std::future::Future<Output = iroha::Result<iroha_torii_shared::status::Status>>,
{
    use tokio::time::{Instant, timeout_at};
    let deadline = Instant::now() + timeout;
    let expired = || eyre!("timed out waiting for non-empty localnet block target {target}");
    while Instant::now() < deadline {
        if let Some(report) = unexpected_exit()? {
            return Err(eyre!(report));
        }
        let result = timeout_at(deadline, read()).await.map_err(|_| expired())?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let delay = match result {
            Ok(status) if !remaining.is_zero() && status.blocks_non_empty >= target => {
                return Ok(status);
            }
            Ok(_) => READY_POLL,
            Err(iroha::Error::Transport {
                kind: iroha::TransportErrorKind::Io(std::io::ErrorKind::ConnectionRefused),
                ..
            }) if target == 1 => READY_POLL,
            Err(
                error @ iroha::Error::StatusUnavailable {
                    reason:
                        Some(
                            iroha::StatusFailureReason::StateBusy
                            | iroha::StatusFailureReason::DeadlineElapsed,
                        ),
                    retry_after,
                },
            ) => {
                let delay = retry_after.unwrap_or(READY_POLL).max(READY_POLL);
                if delay >= remaining {
                    return Err(error.into());
                }
                delay
            }
            Err(error) => return Err(error.into()),
        };
        if delay >= remaining {
            break;
        }
        sleep(delay).await;
    }
    Err(expired())
}

#[tokio::test(start_paused = true)]
async fn localnet_status_requires_genesis_and_retries_only_classified_reads() {
    use iroha::StatusFailureReason::{DeadlineElapsed, StateBusy};
    use iroha_torii_shared::status::Status;
    use std::future::ready;
    for (target, reason) in [(1, StateBusy), (2, DeadlineElapsed)] {
        let mut observations = [
            Ok(Status {
                blocks: target - 1,
                blocks_non_empty: target - 1,
                ..Status::default()
            }),
            Err(iroha::Error::StatusUnavailable {
                reason: Some(reason),
                retry_after: Some(Duration::from_secs(1)),
            }),
            Ok(Status {
                blocks: target,
                blocks_non_empty: target,
                ..Status::default()
            }),
        ]
        .into_iter();
        let start = tokio::time::Instant::now();
        let status = wait_for_blocks_non_empty(
            target,
            Duration::from_secs(2),
            || ready(observations.next().expect("no extra status read")),
            || Ok(None),
        )
        .await
        .unwrap();
        assert_eq!(status.blocks_non_empty, target);
        assert_eq!(start.elapsed(), READY_POLL + Duration::from_secs(1));
    }
}

#[tokio::test(start_paused = true)]
async fn localnet_status_preserves_terminal_errors_and_the_original_deadline() {
    use iroha::StatusFailureReason::{ProfileRestricted, StateBusy};
    for reason in [None, Some(ProfileRestricted), Some(StateBusy)] {
        let mut observations = Some(Err(iroha::Error::StatusUnavailable {
            reason,
            retry_after: (reason == Some(StateBusy)).then_some(Duration::from_secs(1)),
        }));
        let error = wait_for_blocks_non_empty(
            2,
            Duration::from_secs(1),
            || std::future::ready(observations.take().expect("terminal error cannot retry")),
            || Ok(None),
        )
        .await
        .unwrap_err();
        assert!(matches!(error.downcast_ref::<iroha::Error>(),
            Some(iroha::Error::StatusUnavailable { reason: actual, .. }) if *actual == reason));
    }
    let start = tokio::time::Instant::now();
    let error =
        wait_for_blocks_non_empty(1, Duration::from_secs(1), std::future::pending, || Ok(None))
            .await
            .unwrap_err();
    assert!(error.to_string().contains("target 1"));
    assert_eq!(start.elapsed(), Duration::from_secs(1));
}

async fn wait_for_validator_count_and_reducer(
    client: &Client,
    expected_peers: u64,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut last_status_peers: Option<u64> = None;
    let mut reducer_available = false;
    loop {
        if Instant::now() >= deadline {
            let last_validator_count = last_status_peers.map(|peers| peers.saturating_add(1));
            return Err(eyre!(
                "timed out waiting for validator count and reducer readiness: expected_peers={expected_peers}, last_validator_count={last_validator_count:?}, reducer_available={reducer_available}"
            ));
        }
        if let Ok(status) = client.client().status().get().await {
            last_status_peers = Some(status.peers);
            // Status.peers excludes the reporting peer, so add 1 for the validator count.
            if status.peers.saturating_add(1) == expected_peers {
                let status_client = client.clone();
                if let Ok(sumeragi) =
                    read_on_dedicated_thread(move || status_client.client().get_sumeragi_status())
                        .await
                {
                    reducer_available = sumeragi.halted.is_none();
                    if reducer_available {
                        return Ok(());
                    }
                }
            }
        }
        sleep(READY_POLL).await;
    }
}
