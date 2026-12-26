//! A single validator can ask its running daemon to qualify a signed plan.
//! Only the daemon opens the storage backend. The validator key stays in the CLI.
use super::*;
use sorafs_manifest::operator_preseed::live::{LivePreseedPayload, SOCKET_NAME, submit_session};
use std::os::unix::{
    fs::{FileTypeExt as _, MetadataExt as _},
    net::UnixStream,
};

pub(super) struct Store {
    root: iroha_fs::PrivateDirectory,
    endpoint: PathBuf,
    identity: (u64, u64),
    timeout: Duration,
}

fn socket_identity(endpoint: &Path) -> Result<(u64, u64)> {
    let metadata =
        fs::symlink_metadata(endpoint).wrap_err("inspect the live Inrou preseed socket")?;
    if !metadata.file_type().is_socket()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o7777 != 0o600
    {
        return Err(eyre!(
            "live Inrou preseed requires a direct, single-link, same-owner socket with mode 0600"
        ));
    }
    Ok((metadata.dev(), metadata.ino()))
}

impl Store {
    pub(super) fn open(path: &Path, timeout_secs: u64) -> Result<Self> {
        if !(1..=3600).contains(&timeout_secs) {
            return Err(eyre!("--online requires --timeout-secs in 1..=3600"));
        }
        let canonical = canonical_inrou_preseed_target(path)?;
        if canonical.as_os_str() != path.as_os_str() {
            return Err(eyre!(
                "--online requires the exact canonical Inrou store root"
            ));
        }
        let root = iroha_fs::PrivateDirectory::open(path)
            .wrap_err("live Inrou preseed requires a private store root with mode 0700")?;
        let endpoint = root.path().join(SOCKET_NAME);
        let identity = socket_identity(&endpoint)?;
        Ok(Self {
            root,
            endpoint,
            identity,
            timeout: Duration::from_secs(timeout_secs),
        })
    }

    fn revalidate(&self) -> Result<()> {
        self.root.revalidate()?;
        if socket_identity(&self.endpoint)? != self.identity {
            return Err(eyre!(
                "live Inrou preseed socket changed during the session"
            ));
        }
        Ok(())
    }

    fn connect(&self, deadline: Instant) -> Result<UnixStream> {
        self.revalidate()?;
        if Instant::now() >= deadline {
            return Err(eyre!("live Inrou preseed connect deadline expired"));
        }
        // A blocking Unix connect can wait behind a full listen queue. Bound
        // the nonblocking connect with the very same deadline as the transfer.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let stream = runtime
            .block_on(async {
                tokio::time::timeout_at(
                    tokio::time::Instant::from_std(deadline),
                    tokio::net::UnixStream::connect(&self.endpoint),
                )
                .await
            })
            .wrap_err("live Inrou preseed connect deadline expired")?
            .wrap_err("connect to the local Inrou preseed daemon")?;
        if stream.peer_cred()?.uid() != rustix::process::geteuid().as_raw() {
            return Err(eyre!(
                "live Inrou preseed daemon has a different effective user"
            ));
        }
        self.revalidate()?;
        let stream = stream.into_std()?;
        stream.set_nonblocking(false)?;
        Ok(stream)
    }

    pub(super) fn submit(
        self,
        target: &SoraInrouPlacementTargetV1,
        capacity: NonZeroU64,
        artifacts: &[&PreparedSorafsArtifact],
        key: &KeyPair,
        network: &str,
    ) -> Result<OperatorPreseedSessionReceiptV1> {
        let local = ValidatedInrouOperatorPreseedTarget {
            placement: target.clone(),
            store_root: self.root.path().to_owned(),
        };
        let mut ordered = artifacts.to_vec();
        ordered.sort_by(|a, b| a.built.digest_hex.cmp(&b.built.digest_hex));
        let expected = expected_inrou_preseed_receipt_from_parts(&[local], capacity, &ordered)?;
        expected.validate().map_err(eyre::Report::msg)?;
        let payloads = ordered
            .iter()
            .map(|artifact| LivePreseedPayload {
                manifest: &artifact.built.bytes,
                payload: &artifact.payload,
                files: artifact
                    .plan
                    .files
                    .iter()
                    .map(|file| OperatorPreseedFileV1 {
                        path: file.path.clone(),
                        size: file.size,
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        let deadline = inrou_preseed_phase_deadline(self.timeout, "online submission")?;
        let mut stream = self.connect(deadline)?;
        let receipt = submit_session(&mut stream, network, key, &expected, &payloads, deadline)
            .map_err(eyre::Report::msg)
            .wrap_err("live Inrou preseed session failed")?;
        self.revalidate()?;
        if receipt != expected || Instant::now() >= deadline {
            return Err(eyre!(
                "live Inrou preseed did not confirm the exact ingest receipt before the deadline"
            ));
        }
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::PermissionsExt as _, net::UnixListener};

    #[test]
    fn live_store_pins_private_socket_and_uses_bounded_same_user_connect() {
        // Keep the socket below the macOS sun_path limit even with a long TMPDIR.
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let path = fs::canonicalize(temp.path()).unwrap();
        let endpoint = path.join(SOCKET_NAME);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Store::open(&path, 1).is_err());
        let _listener = UnixListener::bind(&endpoint).unwrap();
        fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o660)).unwrap();
        assert!(Store::open(&path, 1).is_err());
        fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(Store::open(&path, 1).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Store::open(&path.join("."), 1).is_err());
        assert!(Store::open(&path, 3601).is_err());
        let store = Store::open(&path, 1).unwrap();
        assert!(store.connect(Instant::now()).is_err());
        store
            .connect(Instant::now() + Duration::from_secs(2))
            .unwrap();
        fs::rename(&endpoint, path.join("original.sock")).unwrap();
        let _replacement = UnixListener::bind(&endpoint).unwrap();
        fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(store.revalidate().is_err());
        fs::remove_file(&endpoint).unwrap();
        std::os::unix::fs::symlink(path.join("original.sock"), &endpoint).unwrap();
        assert!(Store::open(&path, 1).is_err());
    }
}
