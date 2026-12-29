//! Deployment-owned assembly for the stock runtime-provider broker server.
//!
//! This boundary accepts only the sanitized public binding catalog projected
//! by [`IrohaRuntimeProviderBindingsV1`]. Provider credentials, private keys,
//! tokens, attestations, and private evidence remain encapsulated by the
//! deployment-owned backend objects returned by the registry.

use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use clap::Parser;

use super::api::{
    RuntimeProviderBrokerBackendsV1, RuntimeProviderBrokerLifecycleV1,
    RuntimeProviderBrokerReadinessErrorV1, RuntimeProviderBrokerServerErrorV1,
    serve_runtime_provider_broker_v1, serve_runtime_provider_broker_with_fallible_readiness_v1,
    serve_runtime_provider_broker_with_lifecycle_v1,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::runtime_provider_registry::RUNTIME_PROVIDER_CATALOG_MAX_BYTES_V1;
use crate::runtime_provider_registry::{
    IrohaRuntimeProviderBindingsV1, IrohaRuntimeProviderCatalogErrorV1,
    IrohaRuntimeProviderRegistryErrorV1,
};

/// Deployment-owned resolver for the complete broker-server backend set.
///
/// Implementations use stable public handles from `bindings` to locate
/// already-provisioned adapters. Credentials and private material must remain
/// inside those adapters and must never be returned separately, logged, or
/// added to [`iroha_config`]. The stock server independently validates the
/// exact backend set and live provider qualification before publishing
/// readiness or accepting a client.
pub trait RuntimeProviderBrokerBackendRegistryV1: Send + Sync {
    /// Resolve every backend requested by one exact public catalog.
    ///
    /// # Errors
    ///
    /// Returns a payload-free error if any backend is unavailable, missing,
    /// substituted, stale, revoked, test-marked, or otherwise incomplete.
    fn resolve(
        &self,
        bindings: &IrohaRuntimeProviderBindingsV1,
    ) -> Result<RuntimeProviderBrokerBackendsV1, IrohaRuntimeProviderRegistryErrorV1>;
}

/// Fully assembled deployment-owned broker launch.
///
/// Construction retains only the public binding catalog and opaque backend
/// trait objects. It performs no environment discovery and has a deliberately
/// redacted [`Debug`] implementation.
pub struct RuntimeProviderBrokerDeploymentV1 {
    bindings: IrohaRuntimeProviderBindingsV1,
    backends: RuntimeProviderBrokerBackendsV1,
}

impl RuntimeProviderBrokerDeploymentV1 {
    /// Resolve the complete backend set for a non-empty public catalog.
    ///
    /// The deployment registry receives only `bindings`; it never receives the
    /// node configuration from which the catalog was projected.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeProviderBrokerLauncherErrorV1::EmptyCatalog`] when a
    /// broker process was enabled without any provider roles, or preserves the
    /// registry's payload-free failure category when resolution fails.
    pub fn try_new(
        bindings: IrohaRuntimeProviderBindingsV1,
        registry: &dyn RuntimeProviderBrokerBackendRegistryV1,
    ) -> Result<Self, RuntimeProviderBrokerLauncherErrorV1> {
        if bindings.is_empty() {
            return Err(RuntimeProviderBrokerLauncherErrorV1::EmptyCatalog);
        }
        let backends = registry
            .resolve(&bindings)
            .map_err(RuntimeProviderBrokerLauncherErrorV1::BackendRegistry)?;
        Ok(Self { bindings, backends })
    }

    /// Return the number of exact public provider bindings to be served.
    #[must_use]
    pub fn binding_count(&self) -> usize {
        self.bindings.len()
    }

    /// Qualify every backend and serve on the platform-fixed authenticated
    /// endpoint until the server stops.
    ///
    /// Clients may request only canonical non-empty subsets of this exact
    /// qualified catalog, and every operation remains confined to the subset
    /// authenticated for that session.
    ///
    /// # Errors
    ///
    /// Returns a payload-free server error before accepting clients when the
    /// resolved set is missing, extra, substituted, stale, revoked,
    /// test-marked, or live qualification otherwise fails.
    pub fn serve(self) -> Result<(), RuntimeProviderBrokerLauncherErrorV1> {
        serve_runtime_provider_broker_v1(&self.bindings, self.backends)
            .map_err(RuntimeProviderBrokerLauncherErrorV1::Server)
    }

    /// Qualify every backend and serve with caller-owned readiness and shutdown.
    ///
    /// `on_ready` runs only after the complete catalog passes both startup
    /// qualification rounds and the authenticated endpoint is securely bound.
    /// See [`serve_runtime_provider_broker_with_lifecycle_v1`] for the callback
    /// and shutdown contract.
    ///
    /// # Errors
    ///
    /// Returns a payload-free server error before readiness when the resolved
    /// set or any live qualification is not exact.
    pub fn serve_with_lifecycle<R>(
        self,
        lifecycle: Arc<RuntimeProviderBrokerLifecycleV1>,
        on_ready: R,
    ) -> Result<(), RuntimeProviderBrokerLauncherErrorV1>
    where
        R: FnOnce(),
    {
        serve_runtime_provider_broker_with_lifecycle_v1(
            &self.bindings,
            self.backends,
            lifecycle,
            on_ready,
        )
        .map_err(RuntimeProviderBrokerLauncherErrorV1::Server)
    }

    /// Qualify every backend and serve with a fallible readiness publication.
    ///
    /// The broker remains in its starting state until `on_ready` returns
    /// successfully. A callback failure requests shutdown, removes the bound
    /// endpoint before the accept loop, and returns a payload-free server error.
    ///
    /// # Errors
    ///
    /// Returns the same fail-closed categories as [`Self::serve_with_lifecycle`]
    /// plus [`RuntimeProviderBrokerServerErrorV1::ReadinessUnavailable`].
    pub fn serve_with_fallible_readiness<R>(
        self,
        lifecycle: Arc<RuntimeProviderBrokerLifecycleV1>,
        on_ready: R,
    ) -> Result<(), RuntimeProviderBrokerLauncherErrorV1>
    where
        R: FnOnce() -> Result<(), RuntimeProviderBrokerReadinessErrorV1>,
    {
        serve_runtime_provider_broker_with_fallible_readiness_v1(
            &self.bindings,
            self.backends,
            lifecycle,
            on_ready,
        )
        .map_err(RuntimeProviderBrokerLauncherErrorV1::Server)
    }
}

impl fmt::Debug for RuntimeProviderBrokerDeploymentV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeProviderBrokerDeploymentV1")
            .field("chain_id", &self.bindings.chain_id())
            .field("binding_count", &self.bindings.len())
            .finish_non_exhaustive()
    }
}

/// Payload-free deployment broker assembly or serving failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuntimeProviderBrokerLauncherErrorV1 {
    /// A broker process was enabled without any provider role.
    EmptyCatalog,
    /// The deployment registry could not resolve the complete backend set.
    BackendRegistry(IrohaRuntimeProviderRegistryErrorV1),
    /// Live qualification, endpoint security, or serving failed.
    Server(RuntimeProviderBrokerServerErrorV1),
}

impl fmt::Display for RuntimeProviderBrokerLauncherErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCatalog => formatter.write_str("runtime-provider broker catalog is empty"),
            Self::BackendRegistry(error) => fmt::Display::fmt(error, formatter),
            Self::Server(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for RuntimeProviderBrokerLauncherErrorV1 {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::EmptyCatalog => None,
            Self::BackendRegistry(error) => Some(error),
            Self::Server(error) => Some(error),
        }
    }
}

/// Credential-free command-line contract shared by deployment broker binaries.
///
/// The deployment package statically selects and constructs its concrete
/// [`RuntimeProviderBrokerBackendRegistryV1`]. The process CLI accepts only the
/// canonical public catalog path: it has no private-key, credential, dynamic
/// plugin, environment-selector, or endpoint-override argument.
#[derive(Clone, Debug, Parser, PartialEq, Eq)]
#[command(
    name = "sorafs_runtime_provider_broker",
    about = "Serve one exact SoraFS runtime-provider catalog",
    disable_help_subcommand = true
)]
pub struct RuntimeProviderBrokerExecutableArgsV1 {
    /// Absolute path to the canonical secret-free V1 provider catalog.
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    catalog: PathBuf,
}

impl RuntimeProviderBrokerExecutableArgsV1 {
    /// Return the operator-supplied canonical catalog path.
    #[must_use]
    pub fn catalog_path(&self) -> &Path {
        &self.catalog
    }
}

/// Fully assembled process shell for a statically linked deployment broker.
///
/// This type standardizes CLI-to-catalog loading, backend resolution,
/// readiness, shutdown, and server startup. It intentionally cannot discover
/// or dynamically load provider implementations. A deployment package must
/// statically supply a reviewed [`RuntimeProviderBrokerBackendRegistryV1`]
/// whose objects retain all credentials and private material internally.
pub struct RuntimeProviderBrokerExecutableV1 {
    deployment: RuntimeProviderBrokerDeploymentV1,
    lifecycle: Arc<RuntimeProviderBrokerLifecycleV1>,
}

impl RuntimeProviderBrokerExecutableV1 {
    /// Load the exact public catalog and resolve its complete backend set.
    ///
    /// # Errors
    ///
    /// Fails before backend discovery if the platform, path, file metadata,
    /// bounded read, or canonical catalog is invalid. Registry failures remain
    /// payload-free and preserve their exact category.
    pub fn try_from_args(
        args: &RuntimeProviderBrokerExecutableArgsV1,
        registry: &dyn RuntimeProviderBrokerBackendRegistryV1,
    ) -> Result<Self, RuntimeProviderBrokerExecutableErrorV1> {
        Self::try_from_catalog_file(args.catalog_path(), registry)
    }

    /// Load one canonical catalog file and resolve its complete backend set.
    ///
    /// # Errors
    ///
    /// Returns the same fail-closed categories as [`Self::try_from_args`].
    pub fn try_from_catalog_file(
        catalog_path: &Path,
        registry: &dyn RuntimeProviderBrokerBackendRegistryV1,
    ) -> Result<Self, RuntimeProviderBrokerExecutableErrorV1> {
        let bindings = load_runtime_provider_broker_catalog_file_v1(catalog_path)?;
        let deployment = RuntimeProviderBrokerDeploymentV1::try_new(bindings, registry)
            .map_err(RuntimeProviderBrokerExecutableErrorV1::Launcher)?;
        Ok(Self {
            deployment,
            lifecycle: Arc::new(RuntimeProviderBrokerLifecycleV1::new()),
        })
    }

    /// Return the number of exact public bindings selected for this process.
    #[must_use]
    pub fn binding_count(&self) -> usize {
        self.deployment.binding_count()
    }

    /// Clone the orderly-shutdown control for an external supervisor hook.
    #[must_use]
    pub fn lifecycle(&self) -> Arc<RuntimeProviderBrokerLifecycleV1> {
        Arc::clone(&self.lifecycle)
    }

    /// Qualify the complete backend set and serve with caller-owned readiness.
    ///
    /// The callback runs only after both live qualification rounds and secure
    /// endpoint publication. Callers that integrate a native supervisor can
    /// retain [`Self::lifecycle`] and request shutdown from its signal hook.
    ///
    /// # Errors
    ///
    /// Fails before readiness for every incomplete, extra, substituted, stale,
    /// revoked, test-marked, unsupported, or endpoint-insecure deployment.
    pub fn serve<R>(self, on_ready: R) -> Result<(), RuntimeProviderBrokerExecutableErrorV1>
    where
        R: FnOnce(),
    {
        self.deployment
            .serve_with_lifecycle(self.lifecycle, on_ready)
            .map_err(RuntimeProviderBrokerExecutableErrorV1::Launcher)
    }

    /// Serve until SIGINT/SIGTERM or an external lifecycle request shuts down.
    ///
    /// This is the standard process entry for a deployment package without a
    /// native supervisor integration. Signal registration completes before
    /// provider qualification or endpoint publication.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeProviderBrokerExecutableErrorV1::SignalUnavailable`]
    /// before serving when the platform signal listener cannot be installed,
    /// or preserves the ordinary fail-closed serving category.
    pub fn serve_until_shutdown_signal<R>(
        self,
        on_ready: R,
    ) -> Result<(), RuntimeProviderBrokerExecutableErrorV1>
    where
        R: FnOnce(),
    {
        install_runtime_provider_broker_shutdown_signals_v1(Arc::clone(&self.lifecycle))?;
        self.serve(on_ready)
    }

    /// Serve under the checked-in Linux `Type=notify` systemd contract.
    ///
    /// This is the credential-free process entry expected by
    /// `iroha-runtime-provider-broker-v1.service`. It resolves the
    /// systemd-provided `NOTIFY_SOCKET` before provider qualification, installs
    /// SIGINT/SIGTERM handling, and publishes the exact `READY=1` datagram only
    /// from the broker's post-qualification, post-bind readiness callback.
    /// `NOTIFY_SOCKET` is supervisor transport metadata, not a provider or
    /// credential selector.
    ///
    /// A missing, malformed, unreachable, or disappearing notification socket
    /// fails closed. In particular, a send failure unwinds the freshly bound
    /// broker endpoint before a client can be accepted and is converted back to
    /// a payload-free error; transport-specific diagnostics remain inside the
    /// notifier boundary.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeProviderBrokerExecutableErrorV1::UnsupportedPlatform`]
    /// outside Linux,
    /// [`RuntimeProviderBrokerExecutableErrorV1::SystemdNotifyUnavailable`]
    /// when the supervisor notification boundary cannot be resolved or used,
    /// or preserves the ordinary signal and fail-closed serving categories.
    pub fn serve_until_shutdown_signal_with_systemd_notify(
        self,
    ) -> Result<(), RuntimeProviderBrokerExecutableErrorV1> {
        #[cfg(target_os = "linux")]
        {
            let notifier = RuntimeProviderBrokerSystemdNotifierV1::from_process_environment()?;
            install_runtime_provider_broker_shutdown_signals_v1(Arc::clone(&self.lifecycle))?;
            match self
                .deployment
                .serve_with_fallible_readiness(self.lifecycle, move || notifier.publish_ready())
            {
                Err(RuntimeProviderBrokerLauncherErrorV1::Server(
                    RuntimeProviderBrokerServerErrorV1::ReadinessUnavailable,
                )) => Err(RuntimeProviderBrokerExecutableErrorV1::SystemdNotifyUnavailable),
                result => result.map_err(RuntimeProviderBrokerExecutableErrorV1::Launcher),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = self;
            Err(RuntimeProviderBrokerExecutableErrorV1::UnsupportedPlatform)
        }
    }
}

impl fmt::Debug for RuntimeProviderBrokerExecutableV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RuntimeProviderBrokerExecutableV1")
            .field("binding_count", &self.deployment.binding_count())
            .finish_non_exhaustive()
    }
}

/// Payload-free catalog, executable assembly, signal, or serving failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuntimeProviderBrokerExecutableErrorV1 {
    /// The V1 authenticated local transport is unavailable on this platform.
    UnsupportedPlatform,
    /// The catalog path is relative or contains non-normal components.
    InvalidCatalogPath,
    /// The catalog path or its containing directories are not securely owned.
    UntrustedCatalogPath,
    /// The catalog file could not be opened or read safely.
    CatalogUnavailable,
    /// The opened catalog changed while it was being consumed.
    CatalogChanged,
    /// The bounded bytes are not one exact canonical public V1 catalog.
    Catalog(IrohaRuntimeProviderCatalogErrorV1),
    /// The deployment registry, live provider set, or broker server failed.
    Launcher(RuntimeProviderBrokerLauncherErrorV1),
    /// SIGINT/SIGTERM handling could not be installed before serving.
    SignalUnavailable,
    /// The Linux systemd readiness notification boundary was unavailable.
    SystemdNotifyUnavailable,
}

impl fmt::Display for RuntimeProviderBrokerExecutableErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => formatter
                .write_str("runtime-provider broker executable is unsupported on this platform"),
            Self::InvalidCatalogPath => {
                formatter.write_str("runtime-provider broker catalog path is invalid")
            }
            Self::UntrustedCatalogPath => {
                formatter.write_str("runtime-provider broker catalog path is not securely owned")
            }
            Self::CatalogUnavailable => {
                formatter.write_str("runtime-provider broker catalog is unavailable")
            }
            Self::CatalogChanged => {
                formatter.write_str("runtime-provider broker catalog changed while loading")
            }
            Self::Catalog(error) => fmt::Display::fmt(error, formatter),
            Self::Launcher(error) => fmt::Display::fmt(error, formatter),
            Self::SignalUnavailable => formatter
                .write_str("runtime-provider broker shutdown signal listener is unavailable"),
            Self::SystemdNotifyUnavailable => formatter
                .write_str("runtime-provider broker systemd notification boundary is unavailable"),
        }
    }
}

impl std::error::Error for RuntimeProviderBrokerExecutableErrorV1 {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Catalog(error) => Some(error),
            Self::Launcher(error) => Some(error),
            Self::UnsupportedPlatform
            | Self::InvalidCatalogPath
            | Self::UntrustedCatalogPath
            | Self::CatalogUnavailable
            | Self::CatalogChanged
            | Self::SignalUnavailable
            | Self::SystemdNotifyUnavailable => None,
        }
    }
}

/// Load one exact secret-free catalog from a secure absolute file path.
///
/// Linux and macOS require every path component to be a root-owned non-symlink
/// directory not writable by group/other. The final file is opened with
/// `O_NOFOLLOW`, must be a root-owned, single-link regular file with no write
/// or special mode bit, and is read through the fixed 256 KiB ceiling.
/// Windows and other platforms fail before filesystem access because V1 has no
/// authenticated local broker transport there.
///
/// # Errors
///
/// Rejects unsupported platforms, relative or non-normal paths, insecure
/// ownership/modes, symlinks, non-regular or multiply linked files, concurrent
/// mutation, oversized input, and every noncanonical catalog representation.
pub fn load_runtime_provider_broker_catalog_file_v1(
    catalog_path: &Path,
) -> Result<IrohaRuntimeProviderBindingsV1, RuntimeProviderBrokerExecutableErrorV1> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        load_runtime_provider_broker_catalog_file_on_unix_v1(catalog_path)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = catalog_path;
        Err(RuntimeProviderBrokerExecutableErrorV1::UnsupportedPlatform)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RuntimeProviderCatalogFileIdentityV1 {
    device: u64,
    inode: u64,
    length: u64,
    owner: u32,
    mode: u32,
    links: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl RuntimeProviderCatalogFileIdentityV1 {
    fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;

        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            owner: metadata.uid(),
            mode: metadata.mode(),
            links: metadata.nlink(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn trusted_runtime_provider_catalog_owner_uid_v1() -> u32 {
    #[cfg(test)]
    {
        // Unit fixtures cannot install root-owned files. This branch is absent
        // from every production build; the shipped loader accepts root only.
        rustix::process::geteuid().as_raw()
    }
    #[cfg(not(test))]
    {
        0
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn validate_runtime_provider_catalog_path_v1(
    catalog_path: &Path,
) -> Result<(), RuntimeProviderBrokerExecutableErrorV1> {
    use std::{os::unix::fs::MetadataExt as _, path::Component};

    if !catalog_path.is_absolute()
        || catalog_path
            .components()
            .any(|component| !matches!(component, Component::RootDir | Component::Normal(_)))
    {
        return Err(RuntimeProviderBrokerExecutableErrorV1::InvalidCatalogPath);
    }
    let parent = catalog_path
        .parent()
        .ok_or(RuntimeProviderBrokerExecutableErrorV1::InvalidCatalogPath)?;
    let trusted_owner_uid = trusted_runtime_provider_catalog_owner_uid_v1();
    for directory in parent.ancestors() {
        let metadata = std::fs::symlink_metadata(directory)
            .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || (metadata.uid() != 0 && metadata.uid() != trusted_owner_uid)
            || metadata.mode() & 0o022 != 0
        {
            return Err(RuntimeProviderBrokerExecutableErrorV1::UntrustedCatalogPath);
        }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn load_runtime_provider_broker_catalog_file_on_unix_v1(
    catalog_path: &Path,
) -> Result<IrohaRuntimeProviderBindingsV1, RuntimeProviderBrokerExecutableErrorV1> {
    use std::io::Read as _;

    validate_runtime_provider_catalog_path_v1(catalog_path)?;
    let descriptor = rustix::fs::open(
        catalog_path,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::CLOEXEC | rustix::fs::OFlags::NOFOLLOW,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable)?;
    let mut file = std::fs::File::from(descriptor);
    let before_metadata = file
        .metadata()
        .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable)?;
    let before = RuntimeProviderCatalogFileIdentityV1::from_metadata(&before_metadata);
    let trusted_owner_uid = trusted_runtime_provider_catalog_owner_uid_v1();
    if !before_metadata.is_file()
        || before.owner != trusted_owner_uid
        || before.mode & 0o7222 != 0
        || before.links != 1
    {
        return Err(RuntimeProviderBrokerExecutableErrorV1::UntrustedCatalogPath);
    }
    if before.length > RUNTIME_PROVIDER_CATALOG_MAX_BYTES_V1 as u64 {
        return Err(RuntimeProviderBrokerExecutableErrorV1::Catalog(
            IrohaRuntimeProviderCatalogErrorV1::ArtifactTooLarge,
        ));
    }
    let declared_length = usize::try_from(before.length)
        .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable)?;
    let mut bytes = Vec::with_capacity(declared_length);
    (&mut file)
        .take(RUNTIME_PROVIDER_CATALOG_MAX_BYTES_V1 as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable)?;
    if bytes.len() > RUNTIME_PROVIDER_CATALOG_MAX_BYTES_V1 {
        return Err(RuntimeProviderBrokerExecutableErrorV1::Catalog(
            IrohaRuntimeProviderCatalogErrorV1::ArtifactTooLarge,
        ));
    }
    let after = file
        .metadata()
        .map(|metadata| RuntimeProviderCatalogFileIdentityV1::from_metadata(&metadata))
        .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable)?;
    if before != after || bytes.len() != declared_length {
        return Err(RuntimeProviderBrokerExecutableErrorV1::CatalogChanged);
    }
    IrohaRuntimeProviderBindingsV1::load_canonical_v1(&bytes)
        .map_err(RuntimeProviderBrokerExecutableErrorV1::Catalog)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn install_runtime_provider_broker_shutdown_signals_v1(
    lifecycle: Arc<RuntimeProviderBrokerLifecycleV1>,
) -> Result<(), RuntimeProviderBrokerExecutableErrorV1> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::SignalUnavailable)?;
    let (mut interrupt, mut terminate) = {
        let _runtime_scope = runtime.enter();
        let interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::SignalUnavailable)?;
        let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::SignalUnavailable)?;
        (interrupt, terminate)
    };
    std::thread::Builder::new()
        .name("runtime-provider-broker-signal".to_owned())
        .spawn(move || {
            runtime.block_on(async move {
                tokio::select! {
                    _ = interrupt.recv() => {}
                    _ = terminate.recv() => {}
                }
            });
            lifecycle.request_shutdown();
        })
        .map(drop)
        .map_err(|_| RuntimeProviderBrokerExecutableErrorV1::SignalUnavailable)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn install_runtime_provider_broker_shutdown_signals_v1(
    _lifecycle: Arc<RuntimeProviderBrokerLifecycleV1>,
) -> Result<(), RuntimeProviderBrokerExecutableErrorV1> {
    Err(RuntimeProviderBrokerExecutableErrorV1::UnsupportedPlatform)
}

#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
const SYSTEMD_READY_MESSAGE_V1: &[u8] = b"READY=1";

#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
struct RuntimeProviderBrokerSystemdNotifierV1 {
    socket: std::os::unix::net::UnixDatagram,
}

#[cfg(any(target_os = "linux", all(test, target_os = "macos")))]
impl RuntimeProviderBrokerSystemdNotifierV1 {
    #[cfg(target_os = "linux")]
    fn from_process_environment() -> Result<Self, RuntimeProviderBrokerExecutableErrorV1> {
        let notify_socket = std::env::var_os("NOTIFY_SOCKET")
            .ok_or(RuntimeProviderBrokerExecutableErrorV1::SystemdNotifyUnavailable)?;
        Self::try_from_notify_socket(notify_socket.as_os_str())
            .map_err(|()| RuntimeProviderBrokerExecutableErrorV1::SystemdNotifyUnavailable)
    }

    fn try_from_notify_socket(notify_socket: &std::ffi::OsStr) -> Result<Self, ()> {
        use std::os::unix::{ffi::OsStrExt as _, net::UnixDatagram};

        let raw = notify_socket.as_bytes();
        if raw.is_empty() {
            return Err(());
        }
        let socket = UnixDatagram::unbound().map_err(|_| ())?;
        socket
            .set_write_timeout(Some(std::time::Duration::from_secs(1)))
            .map_err(|_| ())?;
        if raw[0] == b'@' {
            #[cfg(target_os = "linux")]
            {
                use std::{os::linux::net::SocketAddrExt as _, os::unix::net::SocketAddr};

                if raw.len() == 1 {
                    return Err(());
                }
                let address = SocketAddr::from_abstract_name(&raw[1..]).map_err(|_| ())?;
                socket.connect_addr(&address).map_err(|_| ())?;
            }
            #[cfg(not(target_os = "linux"))]
            return Err(());
        } else {
            let path = Path::new(notify_socket);
            if !path.is_absolute() {
                return Err(());
            }
            socket.connect(path).map_err(|_| ())?;
        }
        Ok(Self { socket })
    }

    fn publish_ready(self) -> Result<(), RuntimeProviderBrokerReadinessErrorV1> {
        match self.socket.send(SYSTEMD_READY_MESSAGE_V1) {
            Ok(sent) if sent == SYSTEMD_READY_MESSAGE_V1.len() => Ok(()),
            Ok(_) | Err(_) => Err(RuntimeProviderBrokerReadinessErrorV1),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use std::{fs, sync::atomic::AtomicBool};

    use super::*;
    use crate::IrohaRuntimeProviderSlotV1;

    struct RecordingRegistry {
        calls: AtomicUsize,
        outcome: Result<RuntimeProviderBrokerBackendsV1, IrohaRuntimeProviderRegistryErrorV1>,
    }

    impl RecordingRegistry {
        fn available() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                outcome: Ok(RuntimeProviderBrokerBackendsV1::new()),
            }
        }

        fn failing(error: IrohaRuntimeProviderRegistryErrorV1) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                outcome: Err(error),
            }
        }
    }

    impl RuntimeProviderBrokerBackendRegistryV1 for RecordingRegistry {
        fn resolve(
            &self,
            bindings: &IrohaRuntimeProviderBindingsV1,
        ) -> Result<RuntimeProviderBrokerBackendsV1, IrohaRuntimeProviderRegistryErrorV1> {
            assert!(!bindings.is_empty());
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.outcome.clone()
        }
    }

    fn qualified_catalog() -> IrohaRuntimeProviderBindingsV1 {
        IrohaRuntimeProviderBindingsV1::qualified_for_test(
            "sora.production",
            IrohaRuntimeProviderSlotV1::PrivacyCyclePrfProvider,
            "threshold-prf://sorafs/privacy/primary",
            7,
            [0x51; 32],
        )
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn write_catalog_file(bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;

        let root = std::env::current_dir()
            .expect("resolve current directory")
            .canonicalize()
            .expect("canonicalize current directory");
        let directory = tempfile::Builder::new()
            .prefix("runtime-provider-broker-catalog-")
            .tempdir_in(root)
            .expect("create secure catalog directory");
        let path = directory.path().join("providers.norito");
        fs::write(&path, bytes).expect("write catalog fixture");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400))
            .expect("secure catalog fixture");
        (directory, path)
    }

    trait BrokerLogicalCase {
        const OPENING_NAME: &'static str;
        const ATTR_SHA256: &'static str;
        const BODY_SHA256: &'static str;
        const ASSERTION_SHA256: &'static str;
        const ASSERTION_COUNT: usize;
    }

    macro_rules! broker_logical_case {
        ($(#[$attr:meta])* $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
            #[allow(non_camel_case_types)]
            enum $id {}

            impl BrokerLogicalCase for $id {
                const OPENING_NAME: &'static str = $opening_name;
                const ATTR_SHA256: &'static str = $attr_sha;
                const BODY_SHA256: &'static str = $body_sha;
                const ASSERTION_SHA256: &'static str = $assertion_sha;
                const ASSERTION_COUNT: usize = $assertion_count;
            }

            $(#[$attr])*
            fn $id() {
                let _logical_case_inventory = (
                    <$id as BrokerLogicalCase>::OPENING_NAME,
                    <$id as BrokerLogicalCase>::ATTR_SHA256,
                    <$id as BrokerLogicalCase>::BODY_SHA256,
                    <$id as BrokerLogicalCase>::ASSERTION_SHA256,
                    <$id as BrokerLogicalCase>::ASSERTION_COUNT,
                    "7e252ed4c6d546c46a9032daf5e29ca5223a7d5aed5f0d6cb3b72f845c3cf1d2",
                    "dc3b4dd30b671d9a5064b50181c593f6add7d2ec371f1f83198aa4aee0f6a17d",
                    "beabfdefc6bd9b9ee66829736fb477746e67b9e8f061b9f74437d807ffd9268c",
                    "bf07839864a6d3770f27fe01b5328091df0ba710e8f9566cfcd49542eb3a7935",
                    "bbe95d46fb6322185d2aa63e5afee4b9d3adc73615ac39ab6c232bc5fa069f0a",
                    "fd121ca9d4b0e25f26f9558b3b1ed428c18633841fb57cabb3eec14763406255",
                    169,
                );
                $body
            }
        };
    }

    broker_logical_case!(#[test] broker_case_0090, "empty_catalog_is_rejected_without_backend_discovery", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "40344b4a788393edd9ab6f14aa8191ec7e9cc5b5bf73db39b7ce074a32238211", "59c9c6b816f9aecc149bea787175be2e9bf1469efb41f84250fe8755e7467d9a", 2 => { let registry = RecordingRegistry::available(); let result = RuntimeProviderBrokerDeploymentV1::try_new( IrohaRuntimeProviderBindingsV1::empty_for_test("sora.production"), &registry, ); assert_eq!( result.expect_err("an enabled broker requires at least one role"), RuntimeProviderBrokerLauncherErrorV1::EmptyCatalog ); assert_eq!(registry.calls.load(Ordering::Relaxed), 0); });

    broker_logical_case!(#[test] broker_case_0091, "backend_registry_failure_category_is_preserved", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "06937fdf9e9ee4863f8430fcb2f363659c91a1e80a4144ec8281320eeb2b0c6c", "0af14209898eac94dfb01121ebecfda11b20bd7d4d64f3e73345b896f9e2051e", 2 => { let registry = RecordingRegistry::failing(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked); let result = RuntimeProviderBrokerDeploymentV1::try_new(qualified_catalog(), &registry); assert_eq!( result.expect_err("stale provider must reject broker assembly"), RuntimeProviderBrokerLauncherErrorV1::BackendRegistry( IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked ) ); assert_eq!(registry.calls.load(Ordering::Relaxed), 1); });

    broker_logical_case!(#[test] broker_case_0092, "launcher_errors_expose_only_payload_free_sources", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b53c272c237ead7d126a1b01a3184b5b09f83529550ae6d4c593ce3d880c100c", "3da451e17e4fd63b8f14d2dccdebd6ea988452b618411b3ebf229656881ccbd1", 6 => { let empty = RuntimeProviderBrokerLauncherErrorV1::EmptyCatalog; assert_eq!( empty.to_string(), "runtime-provider broker catalog is empty" ); assert!(std::error::Error::source(&empty).is_none()); let registry = RuntimeProviderBrokerLauncherErrorV1::BackendRegistry( IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected, ); assert_eq!( registry.to_string(), "runtime-provider binding is test-marked" ); assert!(std::error::Error::source(&registry).is_some()); let server = RuntimeProviderBrokerLauncherErrorV1::Server( RuntimeProviderBrokerServerErrorV1::BindingMismatch, ); assert_eq!( server.to_string(), "runtime-provider broker binding is not qualified" ); assert!(std::error::Error::source(&server).is_some()); });

    broker_logical_case!(#[test] broker_case_0093, "executable_cli_accepts_only_the_public_catalog_path", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a565bfbe3964d1e7098920099a301acf869c8c045291ee1a197a0fdeaecd2934", "fa12246f54c00c1966c7e770395801c5e4c801e2a0586d01b905614da9166041", 3 => { let args = RuntimeProviderBrokerExecutableArgsV1::try_parse_from([ "sorafs_runtime_provider_broker", "--catalog", "/var/lib/iroha/runtime-provider-catalog-v1.norito", ]) .expect("parse the sole public launcher input"); assert_eq!( args.catalog_path(), Path::new("/var/lib/iroha/runtime-provider-catalog-v1.norito") ); assert!( RuntimeProviderBrokerExecutableArgsV1::try_parse_from([ "sorafs_runtime_provider_broker" ]) .is_err() ); for forbidden in [ "--socket", "--private-key", "--credential", "--backend-plugin", "--test-provider", ] { assert!( RuntimeProviderBrokerExecutableArgsV1::try_parse_from([ "sorafs_runtime_provider_broker", "--catalog", "/var/lib/iroha/runtime-provider-catalog-v1.norito", forbidden, "forbidden", ]) .is_err(), "{forbidden} must not enter the common executable contract" ); } });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0094, "catalog_file_loader_roundtrips_exact_canonical_public_bytes", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "ae85344f549e3181d9e399994c027255324b79ac1e0a79f03e4662ed8320a83f", "bbe5462cede78493fab8bdc73407faf034336df796f1a9043fde2c728a4f0d8c", 1 => { let catalog = qualified_catalog(); let bytes = catalog.export_canonical_v1().expect("encode catalog"); let (_directory, path) = write_catalog_file(&bytes); let loaded = load_runtime_provider_broker_catalog_file_v1(&path) .expect("load secure canonical catalog"); assert_eq!( loaded.export_canonical_v1().expect("re-encode catalog"), bytes ); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0095, "catalog_file_loader_rejects_relative_missing_and_noncanonical_input", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "8164d0a3aa014eb692323dd15cea730662aeac9e1c44630608ab011837b4fe43", "e5044dbe9262db8b2f49a4e19f67c81e8033872c40c5b656bd190128f4384c70", 6 => { let registry = RecordingRegistry::available(); let relative = RuntimeProviderBrokerExecutableV1::try_from_catalog_file( Path::new("providers.norito"), &registry, ); assert!(matches!( relative, Err(RuntimeProviderBrokerExecutableErrorV1::InvalidCatalogPath) )); assert_eq!(registry.calls.load(Ordering::Relaxed), 0); let root = std::env::current_dir() .expect("resolve current directory") .canonicalize() .expect("canonicalize current directory"); let missing = RuntimeProviderBrokerExecutableV1::try_from_catalog_file( &root.join("absent-runtime-provider-catalog-v1.norito"), &registry, ); assert!(matches!( missing, Err(RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable) )); assert_eq!(registry.calls.load(Ordering::Relaxed), 0); let (_directory, path) = write_catalog_file(b"not a canonical catalog"); assert!(matches!( RuntimeProviderBrokerExecutableV1::try_from_catalog_file(&path, &registry), Err(RuntimeProviderBrokerExecutableErrorV1::Catalog( IrohaRuntimeProviderCatalogErrorV1::NonCanonicalEncoding )) )); assert_eq!(registry.calls.load(Ordering::Relaxed), 0); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0096, "catalog_file_loader_rejects_symlink_writable_and_oversized_files", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "e1f339fc3d691af502e1bd8500ff9c725a755cf969524d2a29a6ab788d550a69", "d847382358f3c560ed009ed19643476835674c4d64f3f84dcd274377a61c1765", 4 => { use std::os::unix::{fs::PermissionsExt as _, fs::symlink}; let bytes = qualified_catalog() .export_canonical_v1() .expect("encode catalog"); let (directory, path) = write_catalog_file(&bytes); let symlink_path = directory.path().join("catalog-link.norito"); symlink(&path, &symlink_path).expect("create catalog symlink"); assert!(matches!( load_runtime_provider_broker_catalog_file_v1(&symlink_path), Err(RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable) )); fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) .expect("make catalog owner writable"); assert!(matches!( load_runtime_provider_broker_catalog_file_v1(&path), Err(RuntimeProviderBrokerExecutableErrorV1::UntrustedCatalogPath) )); fs::set_permissions(&path, fs::Permissions::from_mode(0o4400)) .expect("make catalog set-user-ID"); assert!(matches!( load_runtime_provider_broker_catalog_file_v1(&path), Err(RuntimeProviderBrokerExecutableErrorV1::UntrustedCatalogPath) )); let oversized = vec![0xA5; RUNTIME_PROVIDER_CATALOG_MAX_BYTES_V1 + 1]; let (_oversized_directory, oversized_path) = write_catalog_file(&oversized); assert!(matches!( load_runtime_provider_broker_catalog_file_v1(&oversized_path), Err(RuntimeProviderBrokerExecutableErrorV1::Catalog( IrohaRuntimeProviderCatalogErrorV1::ArtifactTooLarge )) )); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0097, "executable_preserves_registry_failure_and_redacts_catalog_details", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "6a60e8c200152be5a998b432409df343c834f4ef42774518e767df57ffc922dc", "a51e8efd7eb986191608b94aeb040a2bac6f8a3631930f5e78c57dac21cb34d0", 7 => { let bytes = qualified_catalog() .export_canonical_v1() .expect("encode catalog"); let (_directory, path) = write_catalog_file(&bytes); let failing = RecordingRegistry::failing(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected); let args = RuntimeProviderBrokerExecutableArgsV1 { catalog: path.clone(), }; assert!(matches!( RuntimeProviderBrokerExecutableV1::try_from_args(&args, &failing), Err(RuntimeProviderBrokerExecutableErrorV1::Launcher( RuntimeProviderBrokerLauncherErrorV1::BackendRegistry( IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected ) )) )); assert_eq!(failing.calls.load(Ordering::Relaxed), 1); let executable = RuntimeProviderBrokerExecutableV1::try_from_catalog_file( &path, &RecordingRegistry::available(), ) .expect("assemble executable shell"); assert_eq!(executable.binding_count(), 1); let debug = format!("{executable:?}"); assert!(debug.contains("binding_count: 1")); assert!(!debug.contains("providers.norito")); assert!(!debug.contains("threshold-prf://sorafs/privacy/primary")); let lifecycle = executable.lifecycle(); lifecycle.request_shutdown(); let ready = AtomicBool::new(false); executable .serve(|| ready.store(true, Ordering::Relaxed)) .expect("pre-requested shutdown exits without endpoint access"); assert!(!ready.load(Ordering::Relaxed)); });

    broker_logical_case!(#[test] broker_case_0098, "executable_errors_are_stable_and_payload_free", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "70e06be32774e1e2f2efc019b30514e7b8e1675f2de3951acfd6aafda11a849d", "f49032e7fa57ac40d5e2cf3af64257b2bdb2b06932d45194b2e2b82bf0f5c27c", 8 => { let catalog = RuntimeProviderBrokerExecutableErrorV1::Catalog( IrohaRuntimeProviderCatalogErrorV1::InvalidBinding, ); assert_eq!( catalog.to_string(), "runtime-provider catalog contains an invalid binding" ); assert!(std::error::Error::source(&catalog).is_some()); for error in [ RuntimeProviderBrokerExecutableErrorV1::UnsupportedPlatform, RuntimeProviderBrokerExecutableErrorV1::InvalidCatalogPath, RuntimeProviderBrokerExecutableErrorV1::UntrustedCatalogPath, RuntimeProviderBrokerExecutableErrorV1::CatalogUnavailable, RuntimeProviderBrokerExecutableErrorV1::CatalogChanged, RuntimeProviderBrokerExecutableErrorV1::SignalUnavailable, RuntimeProviderBrokerExecutableErrorV1::SystemdNotifyUnavailable, ] { assert!(!error.to_string().contains('/')); assert!(std::error::Error::source(&error).is_none()); } let readiness = RuntimeProviderBrokerReadinessErrorV1; assert_eq!( readiness.to_string(), "runtime-provider broker readiness publication failed" ); assert!(std::error::Error::source(&readiness).is_none()); let server = RuntimeProviderBrokerServerErrorV1::ReadinessUnavailable; assert_eq!( server.to_string(), "runtime-provider broker readiness publication is unavailable" ); assert!(std::error::Error::source(&server).is_none()); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0099, "systemd_notifier_rejects_noncanonical_socket_addresses", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "3470d73c5abe1527fd148092e2d9a009b20c8f52988776830f028669a171bb62", "645696281a9d1ec8ac44f3eecc4b16cb1fe400250579102e949cacf0e1630e3a", 1 => { for address in ["", "relative.sock", "@"] { assert!( RuntimeProviderBrokerSystemdNotifierV1::try_from_notify_socket( std::ffi::OsStr::new(address), ) .is_err(), "invalid NOTIFY_SOCKET address must fail: {address:?}" ); } });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0100, "systemd_notifier_publishes_only_exact_ready_datagram", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "3ca7f1e014c3fec9e723ad740983933b13e09a71055f9def13b1bc3b18bd2841", "41e931a223e8170adba051d0d14654ad72a9df2bb01a468f530bb02e315e0a71", 1 => { use std::os::unix::net::UnixDatagram; let directory = tempfile::tempdir().expect("systemd notifier socket directory"); let path = directory.path().join("notify.sock"); let receiver = UnixDatagram::bind(&path).expect("bind fake systemd notification socket"); receiver .set_read_timeout(Some(std::time::Duration::from_secs(1))) .expect("bound fake systemd receive timeout"); let notifier = RuntimeProviderBrokerSystemdNotifierV1::try_from_notify_socket(path.as_os_str()) .expect("connect systemd notifier"); notifier.publish_ready().expect("publish READY=1"); let mut received = [0_u8; 32]; let received_len = receiver.recv(&mut received).expect("receive READY=1"); assert_eq!(&received[..received_len], SYSTEMD_READY_MESSAGE_V1); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0101, "systemd_notifier_rejects_send_after_supervisor_disappears", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "fbf8c3d5da8fb63da06fb26ba3a3c388937fe58d141d4950d3bc179c94e19b6c", "730e617af25bf2d457d27fad4227f2a858d7a2604fe00281d39b72bd32676694", 1 => { use std::os::unix::net::UnixDatagram; let directory = tempfile::tempdir().expect("systemd notifier socket directory"); let path = directory.path().join("notify.sock"); let receiver = UnixDatagram::bind(&path).expect("bind fake systemd notification socket"); let notifier = RuntimeProviderBrokerSystemdNotifierV1::try_from_notify_socket(path.as_os_str()) .expect("connect systemd notifier"); drop(receiver); fs::remove_file(&path).expect("remove stopped systemd notification socket"); assert!(notifier.publish_ready().is_err()); });

    broker_logical_case!(#[test] broker_case_0102, "assembled_launcher_reports_only_public_summary", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "657dc498f603f36dd0ae066eaa25d2dffe86949f04f6a8109da832463921ee89", "d8e2aa27f4901f9a464c418ca41643d70b2e330d5edda75aa6da97f3e24fc037", 5 => { let registry = RecordingRegistry::available(); let deployment = RuntimeProviderBrokerDeploymentV1::try_new(qualified_catalog(), &registry) .expect("assemble public catalog"); assert_eq!(deployment.binding_count(), 1); let debug = format!("{deployment:?}"); assert!(debug.contains("sora.production")); assert!(debug.contains("binding_count: 1")); assert!(!debug.contains("threshold-prf://sorafs/privacy/primary")); assert!(!debug.contains("RuntimeProviderBrokerBackendsV1")); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0103, "serve_rejects_incomplete_backend_set_before_endpoint_access", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "4d23a0120ecbae8063aeab9ff779c18c40469edfafcd6c7a7b67d156779534dd", "5438fe56c02cd437f4c5387617185c2bb94fc5da8503487b4ad51b2630d49b01", 1 => { let registry = RecordingRegistry::available(); let deployment = RuntimeProviderBrokerDeploymentV1::try_new(qualified_catalog(), &registry) .expect("assemble public catalog"); assert_eq!( deployment .serve() .expect_err("missing PRF provider must fail before serving"), RuntimeProviderBrokerLauncherErrorV1::Server( RuntimeProviderBrokerServerErrorV1::BackendSetMismatch ) ); });

    broker_logical_case!(#[cfg(any(target_os = "linux", target_os = "macos"))] #[test] broker_case_0104, "pre_requested_shutdown_suppresses_readiness_callback", "f06f7b63ddc0304fda8c28c696ffc81ef429215b5540a7100a1b8fffa1343975", "df44cb9f05d88fcf138644d483aba5bce51981caab16e6ac5d4524fd7ccb9dfb", "a1d85b43f0d5eb1b5695f30b8e415048bc85c8c495bd987369478f5ba4824603", 1 => { let registry = RecordingRegistry::available(); let deployment = RuntimeProviderBrokerDeploymentV1::try_new(qualified_catalog(), &registry) .expect("assemble public catalog"); let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new()); lifecycle.request_shutdown(); let ready = AtomicBool::new(false); deployment .serve_with_lifecycle(lifecycle, || ready.store(true, Ordering::Relaxed)) .expect("pre-start shutdown exits without endpoint access"); assert!(!ready.load(Ordering::Relaxed)); });
}
