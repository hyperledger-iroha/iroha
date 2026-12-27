//! Retained validator supervision and the native graceful EOF lifecycle fixture.

use super::profile_files::private_log;
#[cfg(windows)]
use color_eyre::eyre::ensure;
use color_eyre::eyre::{Result, WrapErr as _, eyre};
#[cfg(all(windows, test))]
use iroha_fs::ProcessCommand as Command;
use iroha_fs::{PrivateDirectory, ProcessStdio as Stdio, RetainedFile};
use iroha_test_network::{ResolvedAsyncChild as Child, ResolvedCommand, ResolvedProgram};
use std::path::{Path, PathBuf};
use tokio::time::{Instant, timeout_at};

/// Winsock expands the service provider path against the system-wide Windows directory.
#[cfg(windows)]
fn system_windows_directory() -> Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

    let mut buffer = vec![0_u16; 32_768];
    // SAFETY: The buffer is writable for exactly the supplied number of wide characters.
    let count = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if count == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let len = usize::try_from(count)?;
    ensure!(len < buffer.len(), "truncated Windows directory");
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

/// Keep validation and live daemon scratch files inside the private fixture.
pub(super) fn profile_daemon(
    daemon: &ResolvedProgram,
    directory: &Path,
    node_file: &Path,
) -> Result<ResolvedCommand> {
    let mut command = daemon.command()?;
    command.env_clear().current_dir(directory);
    // With a cleared environment, Windows otherwise selects the system directory
    // for the disposable Kura store used by --check-config.
    #[cfg(windows)]
    command
        .env("TMP", directory)
        .env("TEMP", directory)
        .env("SystemRoot", system_windows_directory()?);
    command.arg("--config").arg(node_file);
    Ok(command)
}

/// Enable the actual daemon EOF control only on the platform without Unix signals.
pub(super) fn configure_lifecycle(node: &mut toml::Table) {
    #[cfg(windows)]
    node.insert(
        "lifecycle".into(),
        toml::Value::Table(
            [("exit_on_stdin_close".to_owned(), toml::Value::Boolean(true))]
                .into_iter()
                .collect(),
        ),
    );
    #[cfg(not(windows))]
    let _ = node;
}

/// Refuse first-boot authorization when either original consensus history already exists.
fn require_unused_history(records: &Path, installation: &Path) -> Result<()> {
    for path in [records, installation] {
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(eyre!(
                    "fresh fixture already has consensus history at {}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn check_live_log(directory: &PrivateDirectory, name: &str, original: &RetainedFile) -> Result<()> {
    use iroha_fs::{FileIdentity, FileSnapshot};
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt as _};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL,
    };

    ensure!(
        matches!(
            name.strip_prefix("peer").and_then(|rest| rest.split_once('.')),
            Some((index, "stdout.log" | "stderr.log"))
                if !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
        ),
        "invalid validator log name"
    );
    // A private reader denies delete sharing, which conflicts with the retained
    // writer's DELETE access. A no-follow metadata handle can verify custody
    // and identity without reading the changing log contents.
    original.revalidate()?;
    let named = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory.path().join(name))?;
    FileSnapshot::of(&named, true)?;
    ensure!(
        FileIdentity::of(&named)? == original.identity()?,
        "validator log no longer names its original: {name}"
    );
    original.revalidate()?;
    Ok(())
}

/// Running validators.
pub(super) struct Peers {
    children: Vec<Child>,
    logs: Vec<(String, RetainedFile)>,
    directory: Option<PrivateDirectory>,
}

impl Peers {
    /// Start only the freshly generated seats of this new, private fixture.
    pub(super) fn spawn_fresh(
        daemon: &ResolvedProgram,
        directory: &Path,
        node_files: &[PathBuf],
    ) -> Result<Self> {
        let mut peers = Self {
            children: Vec::new(),
            logs: Vec::new(),
            directory: Some(PrivateDirectory::open_exact(directory)?),
        };
        for node_file in node_files {
            let config = super::read_profile_node(node_file)?;
            require_unused_history(
                &config.sumeragi.records_dir,
                &config.sumeragi.installation_log,
            )?;
        }
        for (index, node_file) in node_files.iter().enumerate() {
            let mut log = |stream: &str| -> Result<Stdio> {
                let name = format!("peer{index}.{stream}.log");
                let original = private_log(&directory.join(&name))?;
                let stream = Stdio::from(original.file().try_clone()?);
                peers.logs.push((name, original));
                Ok(stream)
            };
            let mut command = profile_daemon(daemon, directory, node_file)?;
            command
                .arg("--sumeragi-assert-fresh-key")
                .stdin(if cfg!(windows) {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(log("stdout")?)
                .stderr(log("stderr")?)
                .kill_on_drop(true);
            peers.children.push(command.spawn_async()?);
            peers.check_live_logs()?;
        }
        Ok(peers)
    }

    fn check_live_logs(&self) -> Result<()> {
        // While the daemon appends, length and modification time may change between
        // observations. Authenticate the private single-link name and original descriptor
        // together in the retained directory.
        let directory = self.directory.as_ref().expect("peer original directory");
        directory.read_scope(|reader| {
            #[cfg(windows)]
            let _ = reader;
            for (name, original) in &self.logs {
                #[cfg(windows)]
                check_live_log(directory, name, original)?;
                #[cfg(not(windows))]
                reader.require_same_file(name, original.file(), || {
                    eyre!("validator log no longer names its original: {name}")
                })?;
            }
            Ok(())
        })
    }

    pub(super) fn exited(&mut self) -> Result<Option<String>> {
        self.check_live_logs()?;
        for (index, child) in self.children.iter_mut().enumerate() {
            if let Some(status) = child.try_wait()? {
                return Ok(Some(format!("validator {index} exited: {status}")));
            }
        }
        Ok(None)
    }

    pub(super) async fn stop(&mut self, deadline: Instant) -> Result<()> {
        self.check_live_logs()?;
        #[cfg(unix)]
        for child in &self.children {
            if let Some(pid) = child.id() {
                nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(i32::try_from(pid)?),
                    nix::sys::signal::Signal::SIGTERM,
                )?;
            }
        }
        #[cfg(windows)]
        for child in &mut self.children {
            if child.try_wait()?.is_none() {
                ensure!(
                    child.stdin.is_some(),
                    "validator lost its original EOF control pipe"
                );
                drop(child.stdin.take());
            }
        }
        for child in &mut self.children {
            timeout_at(deadline, child.wait())
                .await
                .wrap_err("validator did not stop")??;
        }
        for (_, original) in &self.logs {
            original.file().sync_all()?;
            original.revalidate()?;
        }
        self.check_live_logs()?;
        self.children.clear();
        Ok(())
    }
}

impl Drop for Peers {
    fn drop(&mut self) {
        if self
            .children
            .iter_mut()
            .any(|child| !matches!(child.try_wait(), Ok(Some(_))))
        {
            // The paired original owner retains termination and native reaping after interruption.
            // Without terminal observation do not discard the logs' original ancestry;
            // retain this bounded failed-run evidence until the test process exits.
            std::mem::forget((std::mem::take(&mut self.logs), self.directory.take()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn winsock_root_names_the_native_system_directory() {
        let root = system_windows_directory().unwrap();
        assert!(root.is_absolute());
        assert!(root.join("System32").join("ws2_32.dll").is_file());
    }

    #[test]
    fn fresh_fixture_refuses_either_surviving_consensus_history() {
        let workspace = super::super::profile_files::workspace().unwrap();
        let records = workspace.path().join("records");
        let installation = workspace.path().join("installation");
        assert!(require_unused_history(&records, &installation).is_ok());
        std::fs::create_dir(&records).unwrap();
        assert!(require_unused_history(&records, &installation).is_err());
        let absent = workspace.path().join("unused");
        let _original = private_log(&installation).unwrap();
        assert!(require_unused_history(&absent, &installation).is_err());
    }

    #[test]
    fn live_log_checks_follow_appends_and_require_the_named_original() {
        use std::io::Write as _;

        let workspace = super::super::profile_files::workspace().unwrap();
        let name = "peer0.stdout.log";
        let original = private_log(&workspace.path().join(name)).unwrap();
        let mut writer = original.file().try_clone().unwrap();
        let mut peers = Peers {
            children: vec![],
            logs: vec![(name.to_owned(), original)],
            directory: Some(PrivateDirectory::open_exact(workspace.path()).unwrap()),
        };
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..16_384 {
                    writer.write_all(b"validator heartbeat\n").unwrap();
                }
            });
            start.wait();
            for _ in 0..32 {
                peers.check_live_logs().unwrap();
            }
        });
        peers.logs[0].1.revalidate().unwrap();
        let other = "peer0.stderr.log";
        let _original = private_log(&workspace.path().join(other)).unwrap();
        peers.logs[0].0 = other.into();
        assert!(peers.check_live_logs().is_err());
        peers.logs[0].0 = "peer1.stdout.log".into();
        assert!(peers.check_live_logs().is_err());
        peers.logs[0].0 = format!("./{name}");
        assert!(peers.check_live_logs().is_err());
        peers.logs[0].0 = name.into();
        peers.check_live_logs().unwrap();
    }

    #[test]
    fn lifecycle_configuration_matches_the_owned_shutdown_transport() {
        let mut node = toml::Table::new();
        node.insert("profile".into(), "sora-nexus-v1-qual".into());
        configure_lifecycle(&mut node);
        assert_eq!(node["profile"].as_str(), Some("sora-nexus-v1-qual"));
        #[cfg(windows)]
        assert_eq!(
            node["lifecycle"]["exit_on_stdin_close"].as_bool(),
            Some(true)
        );
        #[cfg(unix)]
        assert!(!node.contains_key("lifecycle"));
    }

    #[cfg(windows)]
    const EOF_CHILD: &str = "IROHA_PROFILE_PEER_EOF_CHILD";

    #[cfg(windows)]
    #[test]
    fn eof_child() {
        if std::env::var_os(EOF_CHILD).is_none() {
            return;
        }
        use std::io::{Read as _, Write as _};
        println!("profile-peer-ready");
        std::io::stdout().flush().unwrap();
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty());
        println!("profile-peer-observed-eof");
        std::io::stdout().flush().unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stop_closes_the_original_pipe_only_after_ready_and_observes_exit() {
        use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
        let workspace = super::super::profile_files::workspace().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap()).unwrap();
        command
            .args(["--exact", "profile_peers::tests::eof_child", "--nocapture"])
            .env(EOF_CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        let mut child = Child::from_development_child(command.spawn().unwrap()).unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut peers = Peers {
            children: vec![child],
            logs: vec![],
            directory: Some(PrivateDirectory::open_exact(workspace.path()).unwrap()),
        };
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let mut line = String::new();
            assert_ne!(
                timeout_at(deadline, output.read_line(&mut line))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            if line.contains("profile-peer-ready") {
                break;
            }
        }
        assert!(peers.exited().unwrap().is_none());
        assert!(peers.children[0].stdin.is_some());
        peers.stop(deadline).await.unwrap();
        assert!(peers.children.is_empty());
        let mut tail = String::new();
        timeout_at(deadline, output.read_to_string(&mut tail))
            .await
            .unwrap()
            .unwrap();
        assert!(tail.contains("profile-peer-observed-eof"));
        workspace.revalidate().unwrap();
    }
}
