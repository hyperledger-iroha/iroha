#[cfg(all(feature = "privacy-production-enabled", unix))]
impl ProductionSbdAcceptanceBundleRootV1 {
    fn normalized_absolute_components(
        path: &std::path::Path,
    ) -> std::io::Result<Vec<std::ffi::OsString>> {
        use std::os::unix::ffi::OsStrExt as _;
        use std::path::Component;

        if !path.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "acceptance bundle root must be absolute",
            ));
        }
        let mut components = Vec::new();
        let mut normalized = std::path::PathBuf::from("/");
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => {
                    components.push(name.to_owned());
                    normalized.push(name);
                }
                Component::CurDir | Component::ParentDir | Component::Prefix(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "acceptance bundle root must use normalized absolute components",
                    ));
                }
            }
        }
        if components.is_empty() || path.as_os_str().as_bytes() != normalized.as_os_str().as_bytes()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "acceptance bundle root must be a normalized absolute path below root",
            ));
        }
        Ok(components)
    }

    fn normalized_relative_components(relative: &str) -> std::io::Result<Vec<std::ffi::OsString>> {
        use std::os::unix::ffi::OsStrExt as _;
        use std::path::Component;

        let path = std::path::Path::new(relative);
        if path.is_absolute() || relative.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "acceptance bundle file path must be non-empty and relative",
            ));
        }
        let mut components = Vec::new();
        let mut normalized = std::path::PathBuf::new();
        for component in path.components() {
            match component {
                Component::Normal(name) => {
                    components.push(name.to_owned());
                    normalized.push(name);
                }
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "acceptance bundle file path must use normalized components",
                    ));
                }
            }
        }
        if components.is_empty() || path.as_os_str().as_bytes() != normalized.as_os_str().as_bytes()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "acceptance bundle file path must be normalized",
            ));
        }
        Ok(components)
    }

    fn component_c_string(name: &std::ffi::OsStr) -> std::io::Result<std::ffi::CString> {
        use std::os::unix::ffi::OsStrExt as _;

        std::ffi::CString::new(name.as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "acceptance bundle path contains NUL",
            )
        })
    }

    fn open_filesystem_root() -> std::io::Result<File> {
        use std::os::fd::FromRawFd as _;

        let descriptor = unsafe {
            libc::open(
                c"/".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }

    fn open_child_directory(
        parent: &File,
        name: &std::ffi::OsStr,
        create_missing: bool,
    ) -> std::io::Result<File> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};

        let name = Self::component_c_string(name)?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let mut descriptor = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if descriptor < 0
            && create_missing
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound
        {
            let status = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
            if status != 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(std::io::Error::last_os_error());
            }
            if status == 0 {
                // The child entry itself is not durable until its containing
                // directory is synced. This also covers a newly created
                // final bundle root and any newly created ancestors.
                parent.sync_all()?;
            }
            descriptor = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        }
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }

    fn open_absolute_directory(
        path: &std::path::Path,
        create_missing: bool,
    ) -> std::io::Result<File> {
        let components = Self::normalized_absolute_components(path)?;
        let mut directory = Self::open_filesystem_root()?;
        for component in components {
            directory = Self::open_child_directory(&directory, &component, create_missing)?;
        }
        Ok(directory)
    }

    fn exact_identity(file: &File) -> std::io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = file.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    fn require_owned_directory(file: &File) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = file.metadata()?;
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "acceptance bundle directory must be owned by this process",
            ));
        }
        Ok(())
    }

    fn require_owner_private_directory(file: &File) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt as _;

        Self::require_owned_directory(file)?;
        if file.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "acceptance bundle directory must have mode 0700",
            ));
        }
        Ok(())
    }

    fn require_owner_private_file(file: &File) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.nlink() != 1
            || metadata.mode() & 0o7777 != 0o600
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "acceptance bundle file must be singly linked, owner-created, and mode 0600",
            ));
        }
        Ok(())
    }

    fn require_empty(directory: &File) -> std::io::Result<()> {
        use std::ffi::CStr;
        use std::os::fd::AsRawFd as _;

        let duplicate = unsafe { libc::dup(directory.as_raw_fd()) };
        if duplicate < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::close(duplicate);
            }
            return Err(error);
        }
        unsafe {
            libc::rewinddir(stream);
        }
        let mut non_empty = false;
        loop {
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                non_empty = true;
                break;
            }
        }
        if unsafe { libc::closedir(stream) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if non_empty {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "acceptance bundle root must be absent or empty",
            ));
        }
        Ok(())
    }

    fn create(path: std::path::PathBuf) -> std::io::Result<Self> {
        use std::os::fd::AsRawFd as _;

        let directory = Self::open_absolute_directory(&path, true)?;
        Self::require_empty(&directory)?;
        Self::require_owned_directory(&directory)?;
        if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Self::require_owner_private_directory(&directory)?;
        Self::require_empty(&directory)?;
        let (device, inode) = Self::exact_identity(&directory)?;
        Ok(Self {
            path,
            directory,
            device,
            inode,
        })
    }

    fn create_private_file(&self, relative: &str) -> std::io::Result<File> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};

        let mut components = Self::normalized_relative_components(relative)?;
        let file_name = components.pop().expect("validated non-empty relative path");
        let mut directory = self.directory.try_clone()?;
        for component in components {
            directory = Self::open_child_directory(&directory, &component, true)?;
            Self::require_owned_directory(&directory)?;
            if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Self::require_owner_private_directory(&directory)?;
        }
        let file_name = Self::component_c_string(&file_name)?;
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                file_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(descriptor) };
        if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Self::require_owner_private_file(&file)?;
        Ok(file)
    }

    fn write_private_file(&self, relative: &str, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;

        let mut file = self.create_private_file(relative)?;
        file.write_all(bytes)?;
        file.sync_all()
    }

    fn invalid_tree(message: &'static str) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, message)
    }

    fn open_child_file(parent: &File, name: &std::ffi::OsStr) -> std::io::Result<File> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};

        let name = Self::component_c_string(name)?;
        let descriptor = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }

    fn clear_readdir_errno() {
        #[cfg(any(target_vendor = "apple", target_os = "freebsd"))]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(any(target_os = "android", target_os = "netbsd", target_os = "openbsd"))]
        unsafe {
            *libc::__errno() = 0;
        }
        #[cfg(any(target_os = "linux", target_os = "dragonfly"))]
        unsafe {
            *libc::__errno_location() = 0;
        }
    }

    fn readdir_errno() -> Option<i32> {
        #[cfg(any(target_vendor = "apple", target_os = "freebsd"))]
        unsafe {
            return Some(*libc::__error());
        }
        #[cfg(any(target_os = "android", target_os = "netbsd", target_os = "openbsd"))]
        unsafe {
            return Some(*libc::__errno());
        }
        #[cfg(any(target_os = "linux", target_os = "dragonfly"))]
        unsafe {
            return Some(*libc::__errno_location());
        }
        #[allow(unreachable_code)]
        None
    }

    fn directory_entry_names(
        directory: &File,
    ) -> std::io::Result<std::collections::BTreeSet<std::ffi::OsString>> {
        use std::{ffi::CStr, os::fd::AsRawFd as _, os::unix::ffi::OsStringExt as _};

        let duplicate = unsafe { libc::dup(directory.as_raw_fd()) };
        if duplicate < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::close(duplicate);
            }
            return Err(error);
        }
        unsafe {
            libc::rewinddir(stream);
        }
        let mut names = std::collections::BTreeSet::new();
        let mut read_error = None;
        loop {
            Self::clear_readdir_errno();
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                if let Some(errno) = Self::readdir_errno().filter(|errno| *errno != 0) {
                    read_error = Some(std::io::Error::from_raw_os_error(errno));
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            if !names.insert(std::ffi::OsString::from_vec(name.to_vec())) {
                read_error = Some(Self::invalid_tree(
                    "acceptance bundle directory repeated an entry name",
                ));
                break;
            }
        }
        let close_status = unsafe { libc::closedir(stream) };
        if let Some(error) = read_error {
            return Err(error);
        }
        if close_status != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(names)
    }

    fn expected_inventory(
        expected: &[ProductionSbdAcceptanceExpectedFileV1],
    ) -> std::io::Result<(
        std::collections::BTreeMap<std::path::PathBuf, &ProductionSbdAcceptanceExpectedFileV1>,
        std::collections::BTreeSet<std::path::PathBuf>,
    )> {
        let mut files = std::collections::BTreeMap::new();
        let mut directories = std::collections::BTreeSet::new();
        for expected_file in expected {
            let components = Self::normalized_relative_components(&expected_file.path)?;
            let mut relative = std::path::PathBuf::new();
            for (index, component) in components.iter().enumerate() {
                relative.push(component);
                if index + 1 != components.len() {
                    directories.insert(relative.clone());
                }
            }
            if files.insert(relative, expected_file).is_some() {
                return Err(Self::invalid_tree(
                    "acceptance bundle expected inventory contains a duplicate file",
                ));
            }
        }
        if files.keys().any(|path| directories.contains(path)) {
            return Err(Self::invalid_tree(
                "acceptance bundle expected inventory mixes file and directory paths",
            ));
        }
        Ok((files, directories))
    }

    fn verify_expected_file(
        directory: &File,
        name: &std::ffi::OsStr,
        expected: &ProductionSbdAcceptanceExpectedFileV1,
    ) -> std::io::Result<()> {
        use std::{io::Read as _, os::unix::fs::MetadataExt as _};

        let mut file = Self::open_child_file(directory, name)?;
        Self::require_owner_private_file(&file)?;
        let before = file.metadata()?;
        if before.len() != expected.size {
            return Err(Self::invalid_tree(
                "acceptance bundle file has an unexpected size",
            ));
        }
        let mut remaining = expected.size;
        let mut digest = Sha256::new();
        let mut chunk = [0_u8; 64 * 1024];
        while remaining != 0 {
            let take = usize::try_from(remaining.min(chunk.len() as u64))
                .map_err(|_| Self::invalid_tree("acceptance bundle file size overflow"))?;
            file.read_exact(&mut chunk[..take])?;
            digest.update(&chunk[..take]);
            remaining -= take as u64;
        }
        let mut trailing = [0_u8; 1];
        if file.read(&mut trailing)? != 0 || <[u8; 32]>::from(digest.finalize()) != expected.sha256
        {
            return Err(Self::invalid_tree(
                "acceptance bundle file digest does not match the completed inventory",
            ));
        }
        Self::require_owner_private_file(&file)?;
        let after = file.metadata()?;
        if before.dev() != after.dev()
            || before.ino() != after.ino()
            || after.len() != expected.size
        {
            return Err(Self::invalid_tree(
                "acceptance bundle file changed while it was authenticated",
            ));
        }

        let live = Self::open_child_file(directory, name)?;
        Self::require_owner_private_file(&live)?;
        let live_metadata = live.metadata()?;
        if live_metadata.dev() != before.dev()
            || live_metadata.ino() != before.ino()
            || live_metadata.len() != expected.size
        {
            return Err(Self::invalid_tree(
                "acceptance bundle file path changed during finalization",
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn verify_and_sync_directory(
        directory: &File,
        prefix: &std::path::Path,
        expected_files: &std::collections::BTreeMap<
            std::path::PathBuf,
            &ProductionSbdAcceptanceExpectedFileV1,
        >,
        expected_directories: &std::collections::BTreeSet<std::path::PathBuf>,
        seen_files: &mut std::collections::BTreeSet<std::path::PathBuf>,
        seen_directories: &mut std::collections::BTreeSet<std::path::PathBuf>,
    ) -> std::io::Result<()> {
        Self::require_owner_private_directory(directory)?;
        let names = Self::directory_entry_names(directory)?;
        for name in &names {
            let mut relative = prefix.to_path_buf();
            relative.push(name);
            if let Some(expected_file) = expected_files.get(&relative) {
                Self::verify_expected_file(directory, name, expected_file)?;
                if !seen_files.insert(relative) {
                    return Err(Self::invalid_tree(
                        "acceptance bundle file was visited more than once",
                    ));
                }
            } else if expected_directories.contains(&relative) {
                let child = Self::open_child_directory(directory, name, false)?;
                Self::require_owner_private_directory(&child)?;
                let child_identity = Self::exact_identity(&child)?;
                if !seen_directories.insert(relative.clone()) {
                    return Err(Self::invalid_tree(
                        "acceptance bundle directory was visited more than once",
                    ));
                }
                Self::verify_and_sync_directory(
                    &child,
                    &relative,
                    expected_files,
                    expected_directories,
                    seen_files,
                    seen_directories,
                )?;
                let live_child = Self::open_child_directory(directory, name, false)?;
                Self::require_owner_private_directory(&live_child)?;
                if Self::exact_identity(&live_child)? != child_identity {
                    return Err(Self::invalid_tree(
                        "acceptance bundle directory path changed during finalization",
                    ));
                }
            } else {
                return Err(Self::invalid_tree(
                    "acceptance bundle contains an unexpected file or directory",
                ));
            }
        }
        if Self::directory_entry_names(directory)? != names {
            return Err(Self::invalid_tree(
                "acceptance bundle directory changed during finalization",
            ));
        }
        // Child recursion has already synced every descendant. Sync this
        // directory last so its complete set of entries is crash-durable.
        directory.sync_all()
    }

    fn finish(&self, expected: &[ProductionSbdAcceptanceExpectedFileV1]) -> std::io::Result<()> {
        let (expected_files, expected_directories) = Self::expected_inventory(expected)?;
        let mut seen_files = std::collections::BTreeSet::new();
        let mut seen_directories = std::collections::BTreeSet::new();
        Self::verify_and_sync_directory(
            &self.directory,
            std::path::Path::new(""),
            &expected_files,
            &expected_directories,
            &mut seen_files,
            &mut seen_directories,
        )?;
        if seen_files.len() != expected_files.len()
            || expected_files.keys().any(|path| !seen_files.contains(path))
            || seen_directories != expected_directories
        {
            return Err(Self::invalid_tree(
                "acceptance bundle is missing an expected file or directory",
            ));
        }
        let live = Self::open_absolute_directory(&self.path, false)?;
        if Self::exact_identity(&live)? != (self.device, self.inode) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "acceptance bundle root changed identity during export",
            ));
        }
        Self::require_owner_private_directory(&live)?;
        Ok(())
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(all(feature = "privacy-production-enabled", not(unix)))]
#[derive(Debug)]
struct ProductionSbdAcceptanceBundleRootV1 {
    path: std::path::PathBuf,
}

#[cfg(all(feature = "privacy-production-enabled", not(unix)))]
impl ProductionSbdAcceptanceBundleRootV1 {
    fn create(_path: std::path::PathBuf) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "acceptance bundle export requires POSIX descriptor-relative no-follow writes",
        ))
    }

    fn create_private_file(&self, _relative: &str) -> std::io::Result<File> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "acceptance bundle export requires POSIX descriptor-relative no-follow writes",
        ))
    }

    fn write_private_file(&self, _relative: &str, _bytes: &[u8]) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "acceptance bundle export requires POSIX descriptor-relative no-follow writes",
        ))
    }

    fn finish(&self, _expected: &[ProductionSbdAcceptanceExpectedFileV1]) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "acceptance bundle export requires POSIX descriptor-relative no-follow writes",
        ))
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(feature = "privacy-production-enabled")]
fn export_taira_release_catalog_v4(fixture: &ProductionReleaseFixtureV4) -> std::path::PathBuf {
    use std::{
        io::{Read as _, Seek as _, SeekFrom, Write as _},
        path::PathBuf,
    };

    assert!(fixture.taira_release_catalog);
    assert!(fixture.topup_signing_keys.is_empty());
    assert_eq!(
        fixture.manifest.activation_height,
        TAIRA_RELEASE_ACTIVATION_HEIGHT_V4
    );
    assert!(fixture.manifest.withdrawal_height >= TAIRA_RELEASE_MINIMUM_WITHDRAWAL_HEIGHT_V4);

    let output_path = std::env::var_os(TAIRA_RELEASE_CATALOG_DIR_ENV_V4)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            panic!(
                "{TAIRA_RELEASE_CATALOG_DIR_ENV_V4} is required with {TAIRA_RELEASE_ROSTER_ENV_V4}"
            )
        });
    assert!(
        output_path.is_absolute(),
        "{TAIRA_RELEASE_CATALOG_DIR_ENV_V4} must select an absolute owner-private directory"
    );
    let output = ProductionSbdAcceptanceBundleRootV1::create(output_path.clone())
            .unwrap_or_else(|error| {
                panic!(
                    "{TAIRA_RELEASE_CATALOG_DIR_ENV_V4} must be normalized, symlink-free, and absent or empty: {error}"
                )
            });

    let manifest_bytes = norito::to_bytes(&fixture.manifest).expect("encode Taira manifest");
    let manifest_sha256: [u8; 32] = Sha256::digest(&manifest_bytes).into();
    assert_eq!(fixture.promotion_record.manifest_sha256, manifest_sha256);
    let digest = hex::encode(manifest_sha256);
    let release_prefix = format!("catalog/{digest}");
    let release_path = |file_name: &str| format!("{release_prefix}/{file_name}");
    let mut expected = Vec::with_capacity(17);

    let mut write_bytes = |relative: String, bytes: &[u8]| {
        output
            .write_private_file(&relative, bytes)
            .unwrap_or_else(|error| panic!("write Taira release file `{relative}`: {error}"));
        expected.push(ProductionSbdAcceptanceExpectedFileV1::from_bytes(
            &relative, bytes,
        ));
    };

    write_bytes(
        "release-policy-v1.norito".to_owned(),
        &norito::to_bytes(&fixture.policy).expect("encode Taira release policy"),
    );
    write_bytes(release_path("manifest.norito"), &manifest_bytes);
    let mut manifest_json =
        norito::json::to_string_pretty(&fixture.manifest).expect("render Taira manifest JSON");
    assert!(
        manifest_json.contains("\"asset\""),
        "Taira release JSON must expose the canonical `asset` field"
    );
    assert!(
        !manifest_json.contains("\"asset_definition_id\""),
        "Taira release JSON must not rename `asset` for deployment tooling"
    );
    manifest_json.push('\n');
    write_bytes(release_path("manifest.json"), manifest_json.as_bytes());
    write_bytes(
        release_path("manifest.norito.sha256"),
        format!("{digest}\n").as_bytes(),
    );
    write_bytes(
        release_path(
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_RELEASE_ATTESTATION_FILE_NAME_V4,
        ),
        &norito::to_bytes(&fixture.attestation).expect("encode Taira release attestation"),
    );
    write_bytes(
        release_path(
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_BENCHMARK_EVIDENCE_FILE_NAME_V1,
        ),
        &fixture.benchmark_evidence,
    );
    write_bytes(
        release_path(
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_FILE_NAME_V1,
        ),
        &fixture.cryptographic_review,
    );
    write_bytes(
        release_path("promotion-record-v4.norito"),
        &norito::to_bytes(&fixture.promotion_record)
            .expect("encode Taira release promotion record"),
    );
    write_bytes(
        release_path(&fixture.manifest.topup_finality_roster_artifact.file_name),
        &norito::to_bytes(&fixture.topup_roster).expect("encode Taira top-up finality roster"),
    );

    let descriptors = fixture
        .manifest
        .profiles
        .iter()
        .flat_map(|profile| profile.artifacts.iter())
        .collect::<Vec<_>>();
    assert_eq!(descriptors.len(), fixture.framed_artifacts.len());
    drop(write_bytes);
    for (descriptor, framed) in descriptors.iter().zip(&fixture.framed_artifacts) {
        let relative = release_path(&descriptor.file_name);
        let mut destination = output
            .create_private_file(&relative)
            .unwrap_or_else(|error| panic!("create Taira artifact `{relative}`: {error}"));
        let mut source = framed.file.lock().expect("Taira artifact file lock");
        assert!(kagemusha_recursive_spend_file_is_read_only_v4(&source));
        assert_eq!(
            source.metadata().expect("Taira artifact metadata").len(),
            descriptor.size_bytes
        );
        source
            .seek(SeekFrom::Start(0))
            .expect("rewind Taira artifact");
        let mut remaining = descriptor.size_bytes;
        let mut digest_hasher = Sha256::new();
        let mut chunk = [0_u8; 64 * 1024];
        while remaining != 0 {
            let take = usize::try_from(remaining.min(chunk.len() as u64))
                .expect("bounded Taira artifact chunk size");
            source
                .read_exact(&mut chunk[..take])
                .expect("read Taira artifact");
            destination
                .write_all(&chunk[..take])
                .expect("write Taira artifact");
            digest_hasher.update(&chunk[..take]);
            remaining -= take as u64;
        }
        assert_eq!(
            <[u8; 32]>::from(digest_hasher.finalize()),
            descriptor.sha256
        );
        source
            .seek(SeekFrom::Start(0))
            .expect("restore Taira artifact cursor");
        destination.sync_all().expect("sync Taira artifact");
        expected.push(ProductionSbdAcceptanceExpectedFileV1 {
            path: relative,
            size: descriptor.size_bytes,
            sha256: descriptor.sha256,
        });
    }
    output
        .finish(&expected)
        .expect("authenticate exact Taira release catalog export");
    assert_eq!(output.path(), output_path);
    output_path
}

#[cfg(feature = "privacy-production-enabled")]
fn export_production_sbd_acceptance_bundle_v1(
    fixture: &ProductionReleaseFixtureV4,
    lifecycle: &ProductionSbdAcceptanceLifecycleV1,
) -> Option<std::path::PathBuf> {
    use std::{
        io::{Read as _, Seek as _, SeekFrom, Write as _},
        path::{Path, PathBuf},
    };

    const ENV: &str = "IROHA_KAGEMUSHA_SBD_ACCEPTANCE_BUNDLE_DIR";

    enum FilePayload<'a> {
        Bytes(Vec<u8>),
        Artifact(&'a Mutex<File>),
    }

    struct FileEntry<'a> {
        kind: String,
        use_class: &'static str,
        path: String,
        size: u64,
        sha256: [u8; 32],
        payload: FilePayload<'a>,
        secret: bool,
    }

    impl<'a> FileEntry<'a> {
        fn bytes(
            kind: &str,
            use_class: &'static str,
            path: &str,
            bytes: Vec<u8>,
            secret: bool,
        ) -> Self {
            Self {
                kind: kind.to_owned(),
                use_class,
                path: path.to_owned(),
                size: u64::try_from(bytes.len()).expect("acceptance file size fits u64"),
                sha256: Sha256::digest(&bytes).into(),
                payload: FilePayload::Bytes(bytes),
                secret: production_sbd_acceptance_file_secret_v1(kind, secret),
            }
        }

        fn artifact(
            kind: &str,
            path: String,
            size: u64,
            sha256: [u8; 32],
            file: &'a Mutex<File>,
        ) -> Self {
            Self {
                kind: kind.to_owned(),
                use_class: "input",
                path,
                size,
                sha256,
                payload: FilePayload::Artifact(file),
                secret: false,
            }
        }
    }

    fn json_string(value: &str) -> String {
        let mut output = String::with_capacity(value.len() + 2);
        output.push('"');
        for character in value.chars() {
            match character {
                '"' => output.push_str("\\\""),
                '\\' => output.push_str("\\\\"),
                '\n' => output.push_str("\\n"),
                '\r' => output.push_str("\\r"),
                '\t' => output.push_str("\\t"),
                character if character.is_control() => {
                    use std::fmt::Write as _;
                    write!(output, "\\u{:04x}", u32::from(character)).expect("write JSON escape");
                }
                character => output.push(character),
            }
        }
        output.push('"');
        output
    }

    fn write_private_artifact_file(
        root: &ProductionSbdAcceptanceBundleRootV1,
        relative: &str,
        source: &Mutex<File>,
        expected_size: u64,
        expected_sha256: [u8; 32],
    ) {
        let mut destination = root
            .create_private_file(relative)
            .expect("create unmixed production SBD acceptance artifact");
        let mut source = source.lock().expect("production artifact file lock");
        assert!(kagemusha_recursive_spend_file_is_read_only_v4(&source));
        assert_eq!(
            source
                .metadata()
                .expect("production artifact metadata")
                .len(),
            expected_size
        );
        source
            .seek(SeekFrom::Start(0))
            .expect("rewind production artifact for export");
        let mut remaining = expected_size;
        let mut digest = Sha256::new();
        let mut chunk = [0_u8; 64 * 1024];
        while remaining != 0 {
            let take = usize::try_from(remaining.min(chunk.len() as u64))
                .expect("bounded production export chunk length");
            source
                .read_exact(&mut chunk[..take])
                .expect("read production artifact for export");
            destination
                .write_all(&chunk[..take])
                .expect("write production artifact export");
            digest.update(&chunk[..take]);
            remaining -= take as u64;
        }
        let mut trailing = [0_u8; 1];
        assert_eq!(
            source
                .read(&mut trailing)
                .expect("check production export trailing bytes"),
            0
        );
        assert_eq!(<[u8; 32]>::from(digest.finalize()), expected_sha256);
        source
            .seek(SeekFrom::Start(0))
            .expect("restore production artifact export cursor");
        destination
            .sync_all()
            .expect("durably write production SBD acceptance artifact");
    }

    let output = std::env::var_os(ENV).map(PathBuf::from)?;
    assert!(
        output.is_absolute(),
        "{ENV} must select an absolute owner-private directory"
    );
    let output = ProductionSbdAcceptanceBundleRootV1::create(output).unwrap_or_else(|error| {
            panic!(
                "{ENV} must be a normalized, symlink-free, absent-or-empty owner-private directory: {error}"
            )
        });

    let mut files = Vec::<FileEntry<'_>>::new();
    macro_rules! archive {
        ($kind:literal, $use_class:literal, $path:literal, $value:expr, $secret:expr) => {
            files.push(FileEntry::bytes(
                $kind,
                $use_class,
                $path,
                norito::to_bytes($value).expect(concat!("encode ", $kind)),
                $secret,
            ));
        };
    }
    macro_rules! raw {
        ($kind:literal, $use_class:literal, $path:literal, $bytes:expr, $secret:expr) => {
            files.push(FileEntry::bytes(
                $kind,
                $use_class,
                $path,
                ($bytes).to_vec(),
                $secret,
            ));
        };
    }

    archive!(
        "release_manifest_v4",
        "input",
        "release/manifest-v4.norito",
        &fixture.manifest,
        false
    );
    archive!(
        "release_policy_v1",
        "input",
        "release/policy-v1.norito",
        &fixture.policy,
        false
    );
    archive!(
        "release_attestation_v4",
        "input",
        "release/attestation-v4.norito",
        &fixture.attestation,
        false
    );
    raw!(
        "physical_device_benchmark_evidence",
        "input",
        "release/benchmark-evidence.bin",
        &fixture.benchmark_evidence,
        false
    );
    raw!(
        "cryptographic_review_v4",
        "input",
        "release/cryptographic-review-v4.norito",
        &fixture.cryptographic_review,
        false
    );
    archive!(
        "promotion_record_v4",
        "input",
        "release/promotion-record-v4.norito",
        &fixture.promotion_record,
        false
    );
    archive!(
        "topup_finality_roster_v2",
        "input",
        "release/topup-finality-roster-v2.norito",
        &fixture.topup_roster,
        false
    );
    archive!(
        "offline_readiness_v4",
        "input",
        "release/offline-readiness-v4.norito",
        &lifecycle.offline_readiness,
        false
    );
    let descriptors = fixture
        .manifest
        .profiles
        .iter()
        .flat_map(|profile| {
            profile
                .artifacts
                .iter()
                .map(move |descriptor| (profile.parity, descriptor))
        })
        .collect::<Vec<_>>();
    assert_eq!(descriptors.len(), fixture.framed_artifacts.len());
    for ((parity, descriptor), artifact) in descriptors.iter().zip(&fixture.framed_artifacts) {
        use iroha_data_model::offline::{
            KagemushaPastaCycleArtifactKindV4 as Kind, KagemushaPastaCycleParityV1 as Parity,
        };
        let file_name = Path::new(&descriptor.file_name);
        assert_eq!(file_name.file_name(), Some(file_name.as_os_str()));
        let kind = match (*parity, descriptor.kind) {
            (Parity::StepEq, Kind::ParamsIpa) => "recursive_step_eq_params_ipa_v4",
            (Parity::StepEq, Kind::ProvingKey) => "recursive_step_eq_proving_key_v4",
            (Parity::StepEq, Kind::VerifyingKey) => "recursive_step_eq_verifying_key_v4",
            (Parity::StepEq, Kind::BootstrapWitness) => "recursive_step_eq_bootstrap_witness_v4",
            (Parity::StepEp, Kind::ParamsIpa) => "recursive_step_ep_params_ipa_v4",
            (Parity::StepEp, Kind::ProvingKey) => "recursive_step_ep_proving_key_v4",
            (Parity::StepEp, Kind::VerifyingKey) => "recursive_step_ep_verifying_key_v4",
            (Parity::StepEp, Kind::BootstrapWitness) => "recursive_step_ep_bootstrap_witness_v4",
        };
        files.push(FileEntry::artifact(
            kind,
            format!("release/artifacts/{}", descriptor.file_name),
            descriptor.size_bytes,
            descriptor.sha256,
            &artifact.file,
        ));
    }

    archive!(
        "recipient_receive_offer_v2",
        "input",
        "receiver/receive-offer-v2.norito",
        &fixture.receiver_offer,
        false
    );
    archive!(
        "recipient_reference_request_v2",
        "input",
        "receiver/reference-request-v2.norito",
        &fixture.receiver_offer.request,
        false
    );
    archive!(
        "recipient_fresh_request_v2",
        "input",
        "receiver/fresh-request-v2.norito",
        &fixture.fresh_recipient_request,
        false
    );
    archive!(
        "recipient_registration_lineage_v2",
        "input",
        "receiver/registration-lineage-v2.norito",
        &fixture.receiver_offer.lineage,
        false
    );
    raw!(
        "checkpoint_publisher_envelope_v1",
        "input",
        "receiver/checkpoint-envelope-v1.json",
        fixture
            .receiver_offer
            .publisher_checkpoint_envelope
            .as_deref()
            .expect("production SBD checkpoint envelope"),
        false
    );
    let publisher_key = receiver_offer_publisher_key_pair_v1();
    raw!(
        "checkpoint_publisher_public_key_ed25519",
        "input",
        "receiver/checkpoint-publisher-public-key-ed25519.bin",
        publisher_key.public_key().to_bytes().1,
        false
    );
    raw!(
        "trusted_checkpoint_v2",
        "input",
        "receiver/trusted-checkpoint-v2.bin",
        recipient_offer_trusted_checkpoint_v2(&fixture.receiver_offer),
        false
    );
    raw!(
        "receiver_device_private_scalar_p256",
        "input",
        "receiver/device-private-scalar-p256.bin",
        [0x46; 32],
        true
    );
    raw!(
        "receiver_device_public_key_sec1_uncompressed",
        "input",
        "receiver/device-public-key-sec1-uncompressed.bin",
        p256_signing_key()
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes(),
        false
    );
    archive!(
        "receiver_fresh_note_opening_v2",
        "input",
        "receiver/fresh-note-opening-v2.norito",
        &fixture.fresh_recipient_opening,
        true
    );

    archive!(
        "artifact_binding_v4",
        "input",
        "sender/artifact-binding-v4.norito",
        &lifecycle.artifact_binding,
        false
    );
    archive!(
        "sender_note_opening_v2",
        "input",
        "sender/topup-note-opening-v2.norito",
        &lifecycle.sender_opening,
        true
    );
    archive!(
        "topup_zero_frontier_v4",
        "input",
        "sender/topup-zero-frontier-v4.norito",
        &lifecycle.topup_zero_frontier,
        true
    );
    archive!(
        "topup_output_membership_v4",
        "input",
        "sender/topup-output-membership-v4.norito",
        &lifecycle.topup_output_membership,
        true
    );
    archive!(
        "topup_unsigned_v4",
        "input",
        "sender/topup-unsigned-v4.norito",
        &lifecycle.topup_unsigned,
        false
    );
    archive!(
        "topup_anchor_v4",
        "input",
        "sender/topup-anchor-v4.norito",
        &lifecycle.topup_anchor,
        false
    );
    archive!(
        "topup_finality_proof_v2",
        "input",
        "sender/topup-finality-proof-v2.norito",
        &lifecycle.topup_finality_proof,
        false
    );
    archive!(
        "recursive_init_local_v4",
        "input",
        "sender/init-local-v4.norito",
        &lifecycle.init_local,
        true
    );
    archive!(
        "recursive_init_result_v4",
        "input",
        "sender/init-result-v4.norito",
        &lifecycle.init_result,
        true
    );
    archive!(
        "recursive_init_bundle_v4",
        "input",
        "sender/init-bundle-v4.norito",
        &lifecycle.init_result.bundle,
        false
    );
    archive!(
        "recursive_init_membership_witness_v2",
        "input",
        "sender/init-membership-witness-v2.norito",
        &lifecycle.init_result.membership_witness,
        true
    );
    archive!(
        "recursive_init_topup_provenance_v4",
        "input",
        "sender/init-topup-provenance-v4.norito",
        &lifecycle.init_result.topup_provenance,
        false
    );
    archive!(
        "sender_change_opening_v2",
        "input",
        "sender/change-note-opening-v2.norito",
        &lifecycle.change_opening,
        true
    );
    archive!(
        "recursive_append_output_membership_v4",
        "input",
        "sender/append-output-membership-v4.norito",
        &lifecycle.append_output_membership,
        true
    );
    archive!(
        "recursive_append_local_v4",
        "input",
        "sender/append-local-v4.norito",
        &lifecycle.append_local,
        true
    );
    archive!(
        "recursive_verify_local_v4",
        "assertion",
        "expected/verify-local-v4.norito",
        &lifecycle.verify_local,
        false
    );
    archive!(
        "recursive_split_result_v4",
        "assertion",
        "expected/split-result-v4.norito",
        &lifecycle.split_result,
        false
    );
    archive!(
        "recursive_peer_payment_v4",
        "assertion",
        "expected/peer-payment-v4.norito",
        &lifecycle.peer_payment,
        false
    );
    archive!(
        "recursive_verify_result_v4",
        "assertion",
        "expected/verify-result-v4.norito",
        &lifecycle.verify_result,
        false
    );
    archive!(
        "receiver_acknowledgement_payload_v2",
        "assertion",
        "expected/acknowledgement-payload-v2.norito",
        &lifecycle.acknowledgement_payload,
        false
    );
    raw!(
        "receiver_acknowledgement_signature_raw_p256",
        "assertion",
        "expected/acknowledgement-signature-raw-p256.bin",
        &lifecycle.acknowledgement_signature_raw,
        false
    );
    archive!(
        "receiver_acknowledgement_v2",
        "assertion",
        "expected/acknowledgement-v2.norito",
        &lifecycle.acknowledgement,
        false
    );
    archive!(
        "receiver_acknowledgement_verify_result_v2",
        "assertion",
        "expected/acknowledgement-verify-result-v2.norito",
        &lifecycle.acknowledgement_verify_result,
        false
    );

    files.sort_by(|left, right| left.path.cmp(&right.path));
    let mut inventory = String::new();
    for (index, file) in files.iter().enumerate() {
        if index != 0 {
            inventory.push(',');
        }
        use std::fmt::Write as _;
        write!(
            inventory,
            "{{\"kind\":{},\"use\":{},\"path\":{},\"size\":{},\"sha256\":\"{}\",\"secret\":{}}}",
            json_string(&file.kind),
            json_string(file.use_class),
            json_string(&file.path),
            file.size,
            hex::encode(file.sha256),
            file.secret,
        )
        .expect("write production SBD acceptance inventory");
    }
    let previous_request_digest = fixture
        .receiver_offer
        .request
        .digest()
        .expect("reference SBD request digest");
    let fresh_request_digest = fixture
        .fresh_recipient_request
        .digest()
        .expect("fresh SBD request digest");
    assert_ne!(previous_request_digest, fresh_request_digest);
    assert_ne!(
        fixture.receiver_offer.request.request_id,
        fixture.fresh_recipient_request.request_id
    );
    assert_ne!(
        fixture.receiver_offer.request.amount,
        fixture.fresh_recipient_request.amount
    );
    let readiness_artifact_set = lifecycle
        .offline_readiness
        .artifact_set
        .as_ref()
        .expect("production SBD readiness artifact set");
    let readiness_transfer = lifecycle
        .offline_readiness
        .active_transfer_verifier
        .as_ref()
        .expect("production SBD readiness transfer verifier");
    let manifest = format!(
        concat!(
            "{{",
            "\"schema\":\"iroha.kagemusha-sbd-mobile-acceptance-bundle\",",
            "\"bundle_version\":1,",
            "\"trust_scope\":\"self-issued-deterministic-host-mobile-acceptance\",",
            "\"shipping_release_provenance\":false,",
            "\"physical_device_qualified\":false,",
            "\"bridge_abi_version\":{},",
            "\"wire_version\":4,",
            "\"chain_id\":{},",
            "\"canonical_sbd_asset_definition_id\":{},",
            "\"asset_scale\":2,",
            "\"evaluated_block_height\":43,",
            "\"evaluated_block_hash_hex\":{},",
            "\"acceptance_time_ms\":1900000002000,",
            "\"sender_account_id\":{},",
            "\"recipient_account_id\":{},",
            "\"receiver_device_id\":{},",
            "\"artifact_set\":{{",
            "\"generation\":{},",
            "\"manifest_sha256\":{},",
            "\"release_policy_sha256\":{},",
            "\"release_attestation_sha256\":{},",
            "\"activation_height\":{},",
            "\"withdrawal_height\":{},",
            "\"max_proof_bytes\":{},",
            "\"asset_scale\":{}",
            "}},",
            "\"active_transfer_verifier\":{{",
            "\"backend\":{},",
            "\"name\":{},",
            "\"version\":{},",
            "\"circuit_id\":{},",
            "\"commitment\":{},",
            "\"public_inputs_schema_hash\":{},",
            "\"max_proof_bytes\":{},",
            "\"activation_height\":{},",
            "\"withdrawal_height\":{}",
            "}},",
            "\"amounts_atomic\":{{\"topup\":\"1000\",\"reference_request\":\"625\",\"fresh_request\":\"700\",\"sender_change\":\"300\"}},",
            "\"requests\":{{",
            "\"reference_request_id_hex\":\"{}\",",
            "\"reference_request_digest_hex\":\"{}\",",
            "\"fresh_request_id_hex\":\"{}\",",
            "\"fresh_request_digest_hex\":\"{}\",",
            "\"issued_at_ms\":1900000000000,",
            "\"reference_expires_at_ms\":1900000060000,",
            "\"fresh_expires_at_ms\":1900000300000",
            "}},",
            "\"sender_seed\":{{",
            "\"wallet_state_version\":9,",
            "\"status\":\"READY\",",
            "\"init_result_path\":\"sender/init-result-v4.norito\",",
            "\"append_local_path\":\"sender/append-local-v4.norito\",",
            "\"fresh_request_path\":\"receiver/fresh-request-v2.norito\"",
            "}},",
            "\"receiver_seed\":{{",
            "\"wallet_state_version\":9,",
            "\"status\":\"REQUEST_PREPARED\",",
            "\"request_path\":\"receiver/fresh-request-v2.norito\",",
            "\"opening_path\":\"receiver/fresh-note-opening-v2.norito\",",
            "\"device_private_key_path\":\"receiver/device-private-scalar-p256.bin\"",
            "}},",
            "\"expected_outputs_are_assertions_only\":true,",
            "\"files\":[{}]",
            "}}\n"
        ),
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        json_string(fixture.manifest.chain_id.as_str()),
        json_string(&fixture.manifest.asset.to_string()),
        json_string(&lifecycle.offline_readiness.evaluated_block_hash),
        json_string(&lifecycle.topup_anchor.payer.to_string()),
        json_string(&fixture.fresh_recipient_request.recipient().to_string()),
        json_string(fixture.fresh_recipient_request.receiver_device_id()),
        json_string(&readiness_artifact_set.generation),
        json_string(&readiness_artifact_set.manifest_sha256),
        json_string(&readiness_artifact_set.release_policy_sha256),
        json_string(&readiness_artifact_set.release_attestation_sha256),
        readiness_artifact_set.activation_height,
        readiness_artifact_set.withdrawal_height,
        readiness_artifact_set.max_proof_bytes,
        readiness_artifact_set.asset_scale,
        json_string(&readiness_transfer.id.backend),
        json_string(&readiness_transfer.id.name),
        readiness_transfer.version,
        json_string(&readiness_transfer.circuit_id),
        json_string(&readiness_transfer.commitment),
        json_string(&readiness_transfer.public_inputs_schema_hash),
        readiness_transfer.max_proof_bytes,
        readiness_transfer.activation_height,
        readiness_transfer
            .withdrawal_height
            .expect("production SBD transfer verifier withdrawal"),
        hex::encode(fixture.receiver_offer.request.request_id),
        hex::encode(previous_request_digest),
        hex::encode(fixture.fresh_recipient_request.request_id),
        hex::encode(fresh_request_digest),
        inventory,
    );
    let manifest_sha256 = format!(
        "{}  bundle-v1.json\n",
        hex::encode(Sha256::digest(&manifest))
    );
    let mut completed_inventory = files
        .iter()
        .map(|file| ProductionSbdAcceptanceExpectedFileV1 {
            path: file.path.clone(),
            size: file.size,
            sha256: file.sha256,
        })
        .collect::<Vec<_>>();
    completed_inventory.push(ProductionSbdAcceptanceExpectedFileV1::from_bytes(
        "bundle-v1.json",
        manifest.as_bytes(),
    ));
    completed_inventory.push(ProductionSbdAcceptanceExpectedFileV1::from_bytes(
        "bundle-v1.sha256",
        manifest_sha256.as_bytes(),
    ));

    for file in &files {
        match &file.payload {
            FilePayload::Bytes(bytes) => output
                .write_private_file(&file.path, bytes)
                .expect("write production SBD acceptance file"),
            FilePayload::Artifact(source) => {
                write_private_artifact_file(&output, &file.path, source, file.size, file.sha256)
            }
        }
    }
    output
        .write_private_file("bundle-v1.json", manifest.as_bytes())
        .expect("write production SBD acceptance manifest");
    output
        .write_private_file("bundle-v1.sha256", manifest_sha256.as_bytes())
        .expect("write production SBD acceptance manifest digest");
    output
        .finish(&completed_inventory)
        .expect("finish symlink-free production SBD acceptance export");
    Some(output.path().to_owned())
}

#[cfg(feature = "privacy-production-enabled")]
fn run_large_stack_production_sbd_acceptance_test(test: impl FnOnce() + Send + 'static) {
    let handle = std::thread::Builder::new()
        .name("kagemusha-sbd-production-acceptance".to_owned())
        .stack_size(64 * 1024 * 1024)
        .spawn(test)
        .expect("spawn Kagemusha SBD production acceptance thread");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

#[cfg(feature = "privacy-production-enabled")]
fn production_sbd_acceptance_test_body_v1(mut resource_guard: KagemushaV4GuardChannel) {
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 fixture:begin");
    *kagemusha_recursive_spend_installed_artifact_set_registry_v4()
        .lock()
        .expect("installed release registry") = None;
    kagemusha_recursive_spend_artifact_registry_v4()
        .lock()
        .expect("artifact ingest registry")
        .clear();

    resource_guard
        .write_phase("bridge.production-acceptance.artifact-generation.begin")
        .expect("write pre-generation resource-supervisor phase");
    let fixture = production_release_fixture_v4(&mut resource_guard);
    resource_guard
        .write_phase("bridge.production-acceptance.artifact-generation.complete")
        .expect("write post-generation resource-supervisor phase");
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 fixture:complete");
    let manifest_bytes = norito::to_bytes(&fixture.manifest).expect("encode manifest");
    let manifest_sha256: [u8; 32] = Sha256::digest(&manifest_bytes).into();
    assert_eq!(fixture.promotion_record.manifest_sha256, manifest_sha256);
    let descriptors = fixture
        .manifest
        .profiles
        .iter()
        .flat_map(|profile| profile.artifacts.iter())
        .collect::<Vec<_>>();
    assert_eq!(
        descriptors.len(),
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
    );
    assert_eq!(fixture.framed_artifacts.len(), descriptors.len());

    let mut handles = [0_u64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4];
    for ((descriptor, framed), handle) in descriptors
        .iter()
        .zip(&fixture.framed_artifacts)
        .zip(&mut handles)
    {
        let mut framed = framed.file.lock().expect("production artifact file lock");
        assert!(kagemusha_recursive_spend_file_is_read_only_v4(&framed));
        assert_eq!(
            descriptor.size_bytes,
            framed
                .metadata()
                .expect("production artifact metadata")
                .len()
        );
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_recursive_spend_artifact_begin_v4(
                    manifest_bytes.as_ptr(),
                    manifest_bytes.len() as c_ulong,
                    manifest_sha256.as_ptr(),
                    32,
                    descriptor.sha256.as_ptr(),
                    32,
                    handle,
                )
            },
            0,
            "promoted bridge must admit an authenticated real artifact"
        );
        framed
            .seek(SeekFrom::Start(0))
            .expect("rewind production artifact for ingest");
        let mut remaining = descriptor.size_bytes;
        let mut digest = Sha256::new();
        let mut chunk = [0_u8; 64 * 1024];
        while remaining != 0 {
            let take = usize::try_from(remaining.min(chunk.len() as u64))
                .expect("bounded production artifact chunk length");
            framed
                .read_exact(&mut chunk[..take])
                .expect("read production artifact chunk");
            digest.update(&chunk[..take]);
            assert_eq!(
                unsafe {
                    connect_norito_kagemusha_recursive_spend_artifact_write_v4(
                        *handle,
                        chunk.as_ptr(),
                        take as c_ulong,
                    )
                },
                0
            );
            remaining -= take as u64;
        }
        let mut trailing = [0_u8; 1];
        assert_eq!(
            framed
                .read(&mut trailing)
                .expect("check production artifact trailing bytes"),
            0
        );
        assert_eq!(descriptor.sha256, <[u8; 32]>::from(digest.finalize()));
        framed
            .seek(SeekFrom::Start(0))
            .expect("restore production artifact cursor");
        drop(framed);
        assert_eq!(
            connect_norito_kagemusha_recursive_spend_artifact_finalize_v4(*handle),
            0
        );
    }

    let policy_bytes = norito::to_bytes(&fixture.policy).expect("encode release policy");
    let attestation_bytes =
        norito::to_bytes(&fixture.attestation).expect("encode release attestation");
    let promotion_bytes =
        norito::to_bytes(&fixture.promotion_record).expect("encode promotion record");
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_set_install_v4(
                manifest_bytes.as_ptr(),
                manifest_bytes.len() as c_ulong,
                manifest_sha256.as_ptr(),
                32,
                policy_bytes.as_ptr(),
                policy_bytes.len() as c_ulong,
                attestation_bytes.as_ptr(),
                attestation_bytes.len() as c_ulong,
                fixture.benchmark_evidence.as_ptr(),
                fixture.benchmark_evidence.len() as c_ulong,
                fixture.cryptographic_review.as_ptr(),
                fixture.cryptographic_review.len() as c_ulong,
                promotion_bytes.as_ptr(),
                promotion_bytes.len() as c_ulong,
                handles.as_ptr(),
                handles.len() as c_ulong,
            )
        },
        0,
        "the exact signed eight-role release must install"
    );
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 artifact-install:complete");

    let mut capabilities_ptr = ptr::null_mut();
    let mut capabilities_len = 0;
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_recursive_spend_capabilities_v4(
                &mut capabilities_ptr,
                &mut capabilities_len,
            )
        },
        0
    );
    let capabilities_bytes =
        unsafe { slice::from_raw_parts(capabilities_ptr, capabilities_len as usize) }.to_vec();
    connect_norito_free(capabilities_ptr);
    let capabilities = norito::decode_from_bytes::<
        iroha_data_model::offline::KagemushaRecursiveSpendNativeCapabilitiesV4,
    >(&capabilities_bytes)
    .expect("decode installed production capabilities");
    assert!(capabilities.proof_backend_available);
    assert!(capabilities.missing_gates.is_empty());

    let installed = require_kagemusha_recursive_spend_installed_artifact_set_v4()
        .expect("require exact installed production release");
    let verifier = installed
        .runtime_verifier()
        .expect("construct the real terminal verifier from installed artifacts");
    verifier
        .verify_release_qualification_pair_v4(&fixture.live_pair)
        .expect("execute and terminally verify both genuine Eq/Ep proof branches");
    drop(verifier);
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 qualification-pair:verified");

    if fixture.taira_release_catalog {
        resource_guard
            .write_phase("bridge.taira-release.release-key-step-count.begin")
            .expect("write pre-regression resource-supervisor phase");
        production_release_key_step_count_regression_v1(&fixture, installed.as_ref());
        resource_guard
            .write_phase("bridge.taira-release.release-key-step-count.complete")
            .expect("write post-regression resource-supervisor phase");
        let path = export_taira_release_catalog_v4(&fixture);
        eprintln!(
            "wrote exact authenticated Taira release catalog to {}",
            path.display()
        );
        eprintln!("KAGEMUSHA_TAIRA_RELEASE_STAGE_V4 catalog:exported");
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_recursive_spend_artifact_set_uninstall_v4(
                    manifest_sha256.as_ptr(),
                    32,
                )
            },
            0
        );
        eprintln!("KAGEMUSHA_TAIRA_RELEASE_STAGE_V4 uninstall:complete");
        eprintln!("KAGEMUSHA_TAIRA_RELEASE_V4_COMPLETED");
        resource_guard
            .write_phase("bridge.taira-release.complete")
            .expect("write Taira release completion resource-supervisor phase");
        return;
    }

    let lifecycle = production_sbd_acceptance_lifecycle_v1(&fixture, installed.as_ref());
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 lifecycle:complete");
    assert!(lifecycle.verify_result.valid);
    assert_eq!(
        lifecycle
            .peer_payment
            .recipient_bundle
            .statement
            .current_note
            .asset,
        fixture.manifest.asset
    );
    assert_eq!(
        lifecycle
            .peer_payment
            .recipient_bundle
            .statement
            .current_note
            .amount
            .atomic_units,
        700
    );
    assert!(lifecycle.acknowledgement_verify_result.valid);
    if let Some(path) = export_production_sbd_acceptance_bundle_v1(&fixture, &lifecycle) {
        eprintln!(
            "wrote complete production SBD mobile acceptance bundle to {}",
            path.display()
        );
        eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 bundle:exported");
    }

    assert_eq!(
        unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_set_uninstall_v4(
                manifest_sha256.as_ptr(),
                32,
            )
        },
        0
    );
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 uninstall:complete");
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_ACCEPTANCE_V1_COMPLETED");
    resource_guard
        .write_phase("bridge.production-acceptance.complete")
        .expect("write completion resource-supervisor phase");
}

#[cfg(feature = "privacy-production-enabled")]
#[test]
#[ignore = "full production gate performs genuine compact degree-17 Eq/Ep key generation"]
fn recursive_spend_v4_production_feature_installs_and_executes_real_release() {
    let resource_guard = KagemushaV4GuardChannel::require("bridge.production-acceptance.admitted")
        .unwrap_or_else(|error| panic!("{error}"));
    run_large_stack_production_sbd_acceptance_test(move || {
        production_sbd_acceptance_test_body_v1(resource_guard);
    });
}

#[test]
fn taira_release_export_requires_same_key_step_one_to_step_two_regression() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let helper = source
        .split_once("fn production_release_key_step_count_regression_v1(")
        .expect("Taira release-key regression")
        .1
        .split_once("fn production_sbd_offline_readiness_v4(")
        .expect("end of Taira release-key regression")
        .0;
    for required in [
        ".runtime_prover()",
        ".prove_init_v4(",
        ".prove_append_v4(",
        "drop(prover);",
        ".runtime_verifier()",
        ".verify_bundle_operation_v4(&init_bundle",
        ".verify_bundle_operation_v4(&append_bundle",
        "init_bundle.statement.proof_step_count, 1",
        "append_bundle.statement.proof_step_count, 2",
        "init_bundle.statement.peer_hop_count, 0",
        "append_bundle.statement.peer_hop_count, 1",
    ] {
        assert!(
            helper.contains(required),
            "release-key regression omits `{required}`"
        );
    }
    assert_eq!(
        helper.matches(".runtime_prover()").count(),
        1,
        "both recursive steps must reuse one parsed installed prover"
    );
    assert_eq!(
        helper.matches(".runtime_verifier()").count(),
        1,
        "both recursive bundles must reuse one parsed installed verifier"
    );

    let body = source
        .split_once("fn production_sbd_acceptance_test_body_v1(")
        .expect("production acceptance body")
        .1
        .split_once("fn recursive_spend_v4_production_feature_installs_and_executes_real_release()")
        .expect("end of production acceptance body")
        .0;
    let qualification = body
        .find("qualification-pair:verified")
        .expect("qualification-pair gate");
    let regression = body
        .find("production_release_key_step_count_regression_v1(")
        .expect("release-key step-count gate");
    let export = body
        .find("export_taira_release_catalog_v4(")
        .expect("Taira catalog export");
    assert!(
        qualification < regression && regression < export,
        "Taira export must follow both qualification and step-count gates"
    );
}

#[test]
fn recursive_spend_v4_raw_source_authentication_rejects_corrupt_or_incomplete_inventory() {
    let valid = lightweight_authenticated_source_v4();
    authenticate_lightweight_source_inventory_v4(valid)
        .expect("the exact signed eight-role fixture must authenticate");

    let mut tampered = lightweight_authenticated_source_v4();
    {
        let source = Arc::get_mut(&mut tampered).expect("unique source");
        let artifact = &mut source.artifacts[0];
        let mut bytes = Vec::new();
        artifact
            .file
            .lock()
            .expect("artifact lock")
            .read_to_end(&mut bytes)
            .expect("read framed artifact");
        *bytes.last_mut().expect("artifact is non-empty") ^= 0x80;
        artifact.file = Arc::new(Mutex::new(lightweight_read_only_artifact_file_v4(&bytes)));
    }
    assert!(
        authenticate_lightweight_source_inventory_v4(tampered).is_err(),
        "payload tamper must fail before installation"
    );

    let mut trailing = lightweight_authenticated_source_v4();
    {
        let source = Arc::get_mut(&mut trailing).expect("unique source");
        let artifact = &mut source.artifacts[0];
        let mut bytes = Vec::new();
        artifact
            .file
            .lock()
            .expect("artifact lock")
            .read_to_end(&mut bytes)
            .expect("read framed artifact");
        bytes.push(0x55);
        artifact.file = Arc::new(Mutex::new(lightweight_read_only_artifact_file_v4(&bytes)));
    }
    assert!(
        authenticate_lightweight_source_inventory_v4(trailing).is_err(),
        "trailing bytes must fail before installation"
    );

    let mut wrong_role = lightweight_authenticated_source_v4();
    let artifacts = &mut Arc::get_mut(&mut wrong_role)
        .expect("unique source")
        .artifacts;
    let (first, rest) = artifacts.split_at_mut(1);
    std::mem::swap(&mut first[0].file, &mut rest[0].file);
    assert!(
        authenticate_lightweight_source_inventory_v4(wrong_role).is_err(),
        "a pinned file cannot be substituted under another manifest role"
    );

    let mut partial = lightweight_authenticated_source_v4();
    Arc::get_mut(&mut partial)
        .expect("unique source")
        .artifacts
        .pop();
    assert!(
        authenticate_lightweight_source_inventory_v4(partial).is_err(),
        "a partial seven-role inventory must fail"
    );
}

#[test]
fn recursive_spend_v4_installed_source_retains_only_read_only_files() {
    let source = lightweight_authenticated_source_v4();
    for artifact in &source.artifacts {
        let mut file = artifact.file.lock().expect("installed artifact lock");
        assert!(kagemusha_recursive_spend_file_is_read_only_v4(&file));
        assert!(
            file.write_all(b"forbidden post-finalization write")
                .is_err(),
            "the OS capability itself must reject writes after finalization"
        );
    }
    authenticate_lightweight_source_inventory_v4(Arc::clone(&source))
        .expect("failed writes must not alter the qualified source");
}

#[test]
fn recursive_spend_v4_installed_source_serializes_file_access() {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    let source = lightweight_authenticated_source_v4();
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let source = Arc::clone(&source);
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            scope.spawn(move || {
                source
                    .with_selected_file(
                        iroha_data_model::offline::KagemushaPastaCycleParityV1::StepEq,
                        iroha_data_model::offline::KagemushaPastaCycleArtifactKindV4::ParamsIpa,
                        |_| {
                            let current = active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                            peak.fetch_max(current, AtomicOrdering::SeqCst);
                            std::thread::sleep(Duration::from_millis(5));
                            active.fetch_sub(1, AtomicOrdering::SeqCst);
                            Ok(())
                        },
                    )
                    .expect("serialized installed-source access");
            });
        }
    });
    assert_eq!(active.load(AtomicOrdering::SeqCst), 0);
    assert_eq!(peak.load(AtomicOrdering::SeqCst), 1);
}

#[test]
fn recursive_spend_v4_production_acceptance_streams_release_artifacts() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let fixture = source
        .split_once("struct ProductionReleaseFramedArtifactV4")
        .expect("production release artifact file fixture")
        .1
        .split_once("fn production_topup_finality_roster_v2")
        .expect("end of production release fixture")
        .0;
    let exporter = source
        .split_once("fn export_production_sbd_acceptance_bundle_v1")
        .expect("production acceptance exporter")
        .1
        .split_once("fn run_large_stack_production_sbd_acceptance_test")
        .expect("end of production acceptance exporter")
        .0;

    assert!(fixture.contains("file: Mutex<File>"));
    assert!(!fixture.contains("Vec<Vec<u8>>"));
    assert!(exporter.contains("write_private_artifact_file"));
    assert!(exporter.contains("FilePayload::Artifact"));
    assert!(exporter.contains("self-issued-deterministic-host-mobile-acceptance"));
    assert!(exporter.contains("\\\"shipping_release_provenance\\\":false"));
    assert!(exporter.contains("\\\"physical_device_qualified\\\":false"));
    assert!(!exporter.contains("bytes: bytes.clone()"));
}

#[test]
fn recursive_spend_v4_acceptance_inventory_marks_init_result_secret() {
    assert!(production_sbd_acceptance_file_secret_v1(
        "recursive_init_result_v4",
        true
    ));
    assert!(
        std::panic::catch_unwind(|| production_sbd_acceptance_file_secret_v1(
            "recursive_init_result_v4",
            false
        ))
        .is_err(),
        "the inventory builder must fail closed if the embedded membership witness is public"
    );

    let exporter = BRIDGE_SOURCE_FOR_TESTS
        .split_once("fn export_production_sbd_acceptance_bundle_v1")
        .expect("production acceptance exporter")
        .1
        .split_once("fn run_large_stack_production_sbd_acceptance_test")
        .expect("end of production acceptance exporter")
        .0;
    let init_result_entry = exporter
        .split_once("\"recursive_init_result_v4\"")
        .expect("recursive init result inventory entry")
        .1
        .split_once(");")
        .expect("end of recursive init result inventory entry")
        .0;
    assert!(init_result_entry.contains("&lifecycle.init_result"));
    assert!(init_result_entry.trim_end().ends_with("true"));
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
fn canonical_acceptance_export_test_root() -> (tempfile::TempDir, std::path::PathBuf) {
    let temporary = tempfile::tempdir().expect("create acceptance export test directory");
    let canonical = temporary
        .path()
        .canonicalize()
        .expect("canonicalize acceptance export test directory");
    (temporary, canonical)
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[test]
fn recursive_spend_v4_acceptance_export_rejects_symlinked_final_root() {
    use std::os::unix::fs::symlink;

    let (_temporary, base) = canonical_acceptance_export_test_root();
    let target = base.join("real-bundle");
    std::fs::create_dir(&target).expect("create real bundle target");
    let linked_root = base.join("linked-bundle");
    symlink(&target, &linked_root).expect("create final-root symlink");

    ProductionSbdAcceptanceBundleRootV1::create(linked_root)
        .expect_err("the final acceptance bundle root must not be a symlink");
    assert!(
        target
            .read_dir()
            .expect("read untouched symlink target")
            .next()
            .is_none()
    );
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[test]
fn recursive_spend_v4_acceptance_export_rejects_symlinked_ancestor() {
    use std::os::unix::fs::symlink;

    let (_temporary, base) = canonical_acceptance_export_test_root();
    let target_ancestor = base.join("real-ancestor");
    std::fs::create_dir(&target_ancestor).expect("create real ancestor");
    let linked_ancestor = base.join("linked-ancestor");
    symlink(&target_ancestor, &linked_ancestor).expect("create ancestor symlink");

    ProductionSbdAcceptanceBundleRootV1::create(linked_ancestor.join("bundle"))
        .expect_err("every acceptance bundle ancestor must be symlink-free");
    assert!(!target_ancestor.join("bundle").exists());
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[test]
fn recursive_spend_v4_acceptance_export_enforces_normalized_private_tree() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_temporary, base) = canonical_acceptance_export_test_root();
    let non_normalized = std::path::PathBuf::from(format!("{}/./not-normalized", base.display()));
    ProductionSbdAcceptanceBundleRootV1::create(non_normalized)
        .expect_err("non-normalized output roots must fail closed");

    let root_path = base.join("bundle");
    let root = ProductionSbdAcceptanceBundleRootV1::create(root_path.clone())
        .expect("create symlink-free acceptance root");
    root.write_private_file("sender/payload.norito", b"private payload")
        .expect("write descriptor-relative private payload");
    root.finish(&[ProductionSbdAcceptanceExpectedFileV1::from_bytes(
        "sender/payload.norito",
        b"private payload",
    )])
    .expect("finish acceptance export test");

    assert_eq!(
        std::fs::metadata(&root_path)
            .expect("bundle root metadata")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(root_path.join("sender"))
            .expect("bundle child directory metadata")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(root_path.join("sender/payload.norito"))
            .expect("bundle payload metadata")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
fn assert_acceptance_finalization_rejects_v1(case: &str, mutate: impl FnOnce(&std::path::Path)) {
    let (_temporary, base) = canonical_acceptance_export_test_root();
    let root_path = base.join("bundle");
    let root = ProductionSbdAcceptanceBundleRootV1::create(root_path.clone())
        .expect("create adversarial acceptance root");
    root.write_private_file("sender/payload.norito", b"private payload")
        .expect("write adversarial acceptance payload");
    mutate(&root_path);
    let expected = [ProductionSbdAcceptanceExpectedFileV1::from_bytes(
        "sender/payload.norito",
        b"private payload",
    )];
    assert!(root.finish(&expected).is_err(), "{case} must fail closed");
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[test]
fn recursive_spend_v4_acceptance_export_rejects_post_write_content_and_link_mutation() {
    use std::io::{Seek as _, Write as _};

    assert_acceptance_finalization_rejects_v1("same-size content mutation", |root| {
        let path = root.join("sender/payload.norito");
        let mut changed = b"private payload".to_vec();
        changed[0] ^= 1;
        let mut file = OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open payload for same-size mutation");
        file.seek(SeekFrom::Start(0))
            .expect("rewind payload for mutation");
        file.write_all(&changed).expect("mutate payload bytes");
        file.sync_all().expect("sync same-size mutation");
    });
    assert_acceptance_finalization_rejects_v1("truncation", |root| {
        let file = OpenOptions::new()
            .write(true)
            .open(root.join("sender/payload.norito"))
            .expect("open payload for truncation");
        file.set_len(3).expect("truncate acceptance payload");
        file.sync_all().expect("sync truncation");
    });
    assert_acceptance_finalization_rejects_v1("trailing bytes", |root| {
        let mut file = OpenOptions::new()
            .append(true)
            .open(root.join("sender/payload.norito"))
            .expect("open payload for append");
        file.write_all(b"x").expect("append trailing byte");
        file.sync_all().expect("sync appended byte");
    });
    assert_acceptance_finalization_rejects_v1("surviving hardlink", |root| {
        let outside = root
            .parent()
            .expect("acceptance root parent")
            .join("outside-hardlink");
        std::fs::hard_link(root.join("sender/payload.norito"), outside)
            .expect("create deterministic acceptance hardlink");
    });
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[test]
fn recursive_spend_v4_acceptance_export_rejects_exact_tree_mutation() {
    use std::os::unix::fs::symlink;

    assert_acceptance_finalization_rejects_v1("missing expected file", |root| {
        std::fs::remove_file(root.join("sender/payload.norito"))
            .expect("remove expected acceptance file");
    });
    assert_acceptance_finalization_rejects_v1("unexpected file", |root| {
        std::fs::write(root.join("unexpected"), b"unexpected")
            .expect("create unexpected acceptance file");
    });
    assert_acceptance_finalization_rejects_v1("unexpected directory", |root| {
        std::fs::create_dir(root.join("unexpected-directory"))
            .expect("create unexpected acceptance directory");
    });
    assert_acceptance_finalization_rejects_v1("leaf symlink swap", |root| {
        let payload = root.join("sender/payload.norito");
        let moved = root
            .parent()
            .expect("acceptance root parent")
            .join("moved-payload");
        std::fs::rename(&payload, &moved).expect("move expected acceptance payload");
        symlink(&moved, &payload).expect("replace acceptance payload with symlink");
    });
    assert_acceptance_finalization_rejects_v1("intermediate symlink swap", |root| {
        let sender = root.join("sender");
        let moved = root
            .parent()
            .expect("acceptance root parent")
            .join("moved-sender");
        std::fs::rename(&sender, &moved).expect("move expected acceptance directory");
        symlink(&moved, &sender).expect("replace acceptance directory with symlink");
    });
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[test]
fn recursive_spend_v4_acceptance_export_rejects_mode_and_root_identity_mutation() {
    use std::os::unix::fs::PermissionsExt as _;

    assert_acceptance_finalization_rejects_v1("file mode mutation", |root| {
        std::fs::set_permissions(
            root.join("sender/payload.norito"),
            std::fs::Permissions::from_mode(0o640),
        )
        .expect("weaken acceptance payload mode");
    });
    assert_acceptance_finalization_rejects_v1("directory mode mutation", |root| {
        std::fs::set_permissions(root.join("sender"), std::fs::Permissions::from_mode(0o750))
            .expect("weaken acceptance directory mode");
    });
    assert_acceptance_finalization_rejects_v1("root identity replacement", |root| {
        let moved = root
            .parent()
            .expect("acceptance root parent")
            .join("moved-bundle");
        std::fs::rename(root, &moved).expect("move original acceptance root");
        std::fs::create_dir(root).expect("replace acceptance root directory");
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))
            .expect("make replacement acceptance root private");
    });
}

#[test]
fn recursive_spend_v4_prover_and_terminal_verifier_lifetimes_do_not_overlap() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let append = source
        .split_once("fn execute_kagemusha_recursive_spend_append_v4")
        .expect("recursive append lifecycle")
        .1
        .split_once("fn execute_kagemusha_recursive_spend_redeem_v4")
        .expect("end of recursive append lifecycle")
        .0;
    let redeem = source
        .split_once("fn execute_kagemusha_recursive_spend_redeem_v4")
        .expect("recursive redemption lifecycle")
        .1
        .split_once("fn execute_kagemusha_recursive_spend_verify_v4")
        .expect("end of recursive redemption lifecycle")
        .0;

    let assert_verifier_prover_verifier = |implementation: &str| {
        let first_verifier = implementation
            .find("runtime_verifier()?")
            .expect("verify authenticated input before proving");
        let prover = implementation
            .find("runtime_prover()?")
            .expect("construct the operation prover");
        let final_verifier = implementation
            .rfind("runtime_verifier()?")
            .expect("terminally verify the produced output");
        assert!(first_verifier < prover);
        assert!(prover < final_verifier);
    };
    assert_verifier_prover_verifier(append);
    assert_verifier_prover_verifier(redeem);
    assert!(append.contains("drop(prover);"));
    assert!(append.contains("drop(verifier);"));
    assert!(redeem.contains("let pair = {\n                let prover"));
}

#[test]
fn recursive_spend_v4_live_capability_requires_exact_eight_role_inventory() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let install = source
            .split_once("fn install_authenticated_kagemusha_recursive_spend_artifact_set_v4")
            .expect("V4 atomic installer")
            .1
            .split_once("pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_artifact_set_install_v4")
            .expect("end of V4 atomic installer")
            .0;
    let capabilities = source
        .split_once(
            "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_capabilities_v4",
        )
        .expect("V4 capability entrypoint")
        .1
        .split_once("fn verify_kagemusha_topup_roster_binding_v4")
        .expect("end of V4 capability entrypoint")
        .0;

    assert!(install.contains("KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4"));
    assert!(install.contains("observed_descriptors != expected_descriptors"));
    assert!(install.contains("qualify_kagemusha_authenticated_artifact_source_v4"));
    assert!(install.contains("Arc::ptr_eq(current, snapshot)"));
    let snapshot = install
        .find("let (source_artifacts, snapshots) = {")
        .expect("snapshot ingest handles under the registry lock");
    let qualification = install
        .find("let qualified_source = Arc::new(")
        .expect("core-qualify the pinned source");
    let identity_recheck = install[qualification..]
        .find("let mut registry = kagemusha_recursive_spend_artifact_registry_v4()")
        .map(|offset| qualification + offset)
        .expect("reacquire the registry for identity validation");
    assert!(snapshot < qualification);
    assert!(qualification < identity_recheck);
    assert!(!install.contains("installed.authenticated_payload("));
    assert!(!install.contains("installed.authenticated_verifier_artifacts()"));
    assert!(!install.contains("installed.authenticated_prover_artifacts()"));
    assert!(!source.contains("KagemushaRecursiveSpendSourceQualificationV4"));
    assert!(!source.contains("fn authenticated_payload("));
    assert!(!source.contains("fn authenticated_verifier_artifacts("));
    assert!(!source.contains("fn authenticated_prover_artifacts("));
    assert!(capabilities.contains("installed.validate_live_inventory()?"));
    assert!(!capabilities.contains("installed.authenticated_verifier_artifacts()?"));
    assert!(!capabilities.contains("installed.authenticated_prover_artifacts()?"));

    let exact = iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4.to_vec();
    let is_complete = |roles: &[&str]| {
        roles == exact.as_slice()
            && roles
                .iter()
                .filter(|role| role.contains("proving_key"))
                .count()
                == 2
            && roles
                .iter()
                .filter(|role| role.contains("verifying_key"))
                .count()
                == 2
            && roles
                .iter()
                .filter(|role| role.contains("bootstrap_witness"))
                .count()
                == 2
    };
    assert!(!is_complete(&exact[..7]), "a 7/8 inventory is never live");
    assert!(!is_complete(
        &exact
            .iter()
            .copied()
            .filter(|role| !role.contains("proving_key"))
            .collect::<Vec<_>>()
    ));
    assert!(!is_complete(
        &exact
            .iter()
            .copied()
            .filter(|role| {
                !role.contains("verifying_key") && !role.contains("bootstrap_witness")
            })
            .collect::<Vec<_>>()
    ));
    assert!(is_complete(&exact));
}

fn sample_account(seed: u8) -> AccountId {
    let keypair = fixture_key_pair(seed);
    AccountId::new(keypair.public_key().clone())
}

fn sample_asset(account: AccountId) -> AssetId {
    let definition = AssetDefinitionId::new(
        DomainId::try_new("offline", "universal").expect("domain id"),
        "xor".parse().expect("asset definition name"),
    );
    AssetId::new(definition, account)
}

fn redemption_change_prepare_request_v4() -> KagemushaRecursiveSpendRedemptionChangePrepareRequestV4
{
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LAYOUT_VERSION_V2,
        KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V2,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4, KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        KagemushaPastaCycleParityV1, KagemushaPastaCycleProofEnvelopeV4,
        KagemushaRecursiveSpendArtifactBindingV4, KagemushaRecursiveSpendBranchClaimV2,
        KagemushaRecursiveSpendBundleV4, KagemushaRecursiveSpendOperationVectorV4,
        KagemushaRecursiveSpendProofV4, KagemushaRecursiveSpendPublicStatementV4,
        KagemushaRecursiveSpendStateBoundaryV2, KagemushaRecursiveSpendTopUpAnchorRefV2,
        KagemushaScaledAmountV2, kagemusha_recursive_spend_lineage_root_v2,
        kagemusha_recursive_spend_verifier_key_id_v4,
    };

    let chain_id: ChainId = "kagemusha-redemption-change-c-ffi"
        .parse()
        .expect("chain id");
    let asset = sample_asset(sample_account(63)).definition().clone();
    let input_opening = KagemushaNoteOpeningV2 {
        spend_key: [0x91; 32],
        rho: [0x92; 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"redemption-change-c-ffi-input",
        ),
    };
    let input_amount = KagemushaScaledAmountV2::new(1_000, 2).expect("input amount");
    let current_note =
        derive_kagemusha_owned_note_v2(&chain_id, &asset, input_amount, &input_opening)
            .expect("current note");
    let anchor_ref = KagemushaRecursiveSpendTopUpAnchorRefV2 {
        topup_operation_id: [0x93; 32],
        anchor_digest: [0x94; 32],
    };
    let lineage_root =
        kagemusha_recursive_spend_lineage_root_v2(anchor_ref.anchor_digest).expect("lineage root");
    let artifact_binding = KagemushaRecursiveSpendArtifactBindingV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        generation: "redemption-change-c-ffi".to_owned(),
        manifest_sha256: [0x95; 32],
    };
    let verifier_key_id = kagemusha_recursive_spend_verifier_key_id_v4(
        KagemushaPastaCycleParityV1::StepEq,
        artifact_binding.manifest_sha256,
    );
    let statement = KagemushaRecursiveSpendPublicStatementV4 {
        chain_id,
        asset,
        asset_scale: input_amount.scale,
        final_root: [0x96; 32],
        next_zero_leaf_index: 1,
        topup_anchor_refs: vec![anchor_ref],
        proof_step_count: 1,
        peer_hop_count: 0,
        current_note,
        branch_claims: vec![
            KagemushaRecursiveSpendBranchClaimV2::root(lineage_root).expect("root branch claim"),
        ],
        transition: None,
        artifact_binding: artifact_binding.clone(),
        verifier_key_id: verifier_key_id.clone(),
    };
    let public_statement_digest = statement.digest().expect("valid statement digest");
    let mut operation_limbs = [0_u32; KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4];
    operation_limbs[0] = 1;
    let operation = KagemushaRecursiveSpendOperationVectorV4 {
        limbs: operation_limbs,
    };
    let mut state_limbs = vec![0_u32; KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V2];
    state_limbs[0] = KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LAYOUT_VERSION_V2;
    let proof_envelope = KagemushaPastaCycleProofEnvelopeV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
        proof_backend: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4.to_owned(),
        transcript_profile: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4.to_owned(),
        step_eq_circuit_id: KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4.to_owned(),
        step_ep_circuit_id: KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4.to_owned(),
        artifact_generation: artifact_binding.generation.clone(),
        manifest_sha256: artifact_binding.manifest_sha256,
        step_eq_parameter_generation: "redemption-change-eq-params".to_owned(),
        step_ep_parameter_generation: "redemption-change-ep-params".to_owned(),
        step_eq_circuit_params_sha256: [0x97; 32],
        step_ep_circuit_params_sha256: [0x98; 32],
        step_eq_verifier_key_sha256: [0x99; 32],
        step_ep_verifier_key_sha256: [0x9a; 32],
        state_boundary: KagemushaRecursiveSpendStateBoundaryV2::new(state_limbs)
            .expect("state boundary"),
        proof: ProofBox::new(
            KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4.into(),
            vec![0x9b],
        ),
    };
    let bundle = KagemushaRecursiveSpendBundleV4 {
        statement,
        operation,
        recursive_proof: KagemushaRecursiveSpendProofV4 {
            verifier_key_id,
            public_statement_digest,
            proof_envelope,
        },
    };
    bundle
        .validate_public_binding()
        .expect("fixture must be a fully bound V4 bundle");
    let request = KagemushaRecursiveSpendRedemptionChangePrepareRequestV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_VERSION_V4,
        bundle,
        input_opening,
        change_amount: KagemushaScaledAmountV2::new(375, 2).expect("change amount"),
        operation_id: [0x9c; 32],
        entropy: [0x9d; 32],
    };
    request.validate().expect("valid preparation request");
    request
}

fn peer_split_recipient_request_v4(
    bundle: &iroha_data_model::offline::KagemushaRecursiveSpendBundleV4,
    payment_amount: KagemushaScaledAmountV2,
    seed: u8,
) -> iroha_data_model::offline::KagemushaRecipientPaymentRequestV2 {
    peer_split_recipient_request_for_asset_v4(
        &bundle.statement.chain_id,
        &bundle.statement.asset,
        payment_amount,
        seed,
    )
}

fn peer_split_recipient_request_for_asset_v4(
    chain_id: &ChainId,
    asset: &AssetDefinitionId,
    payment_amount: KagemushaScaledAmountV2,
    seed: u8,
) -> iroha_data_model::offline::KagemushaRecipientPaymentRequestV2 {
    peer_split_recipient_request_for_asset_and_request_v4(
        chain_id,
        asset,
        payment_amount,
        seed,
        seed,
        1_900_000_000_000,
        1_900_000_060_000,
    )
}

fn peer_split_recipient_opening_for_request_seed_v4(request_seed: u8) -> KagemushaNoteOpeningV2 {
    KagemushaNoteOpeningV2 {
        spend_key: [request_seed.wrapping_add(1); 32],
        rho: [request_seed.wrapping_add(2); 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"peer-split-recipient-output",
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn peer_split_recipient_request_for_asset_and_request_v4(
    chain_id: &ChainId,
    asset: &AssetDefinitionId,
    payment_amount: KagemushaScaledAmountV2,
    receiver_seed: u8,
    request_seed: u8,
    issued_at_ms: u64,
    expires_at_ms: u64,
) -> iroha_data_model::offline::KagemushaRecipientPaymentRequestV2 {
    use iroha_data_model::offline::{
        KagemushaDevicePublicKeyV2, KagemushaDeviceSignatureV2,
        KagemushaRecipientPaymentRequestSigningPayloadV2,
    };

    let signing_key = p256_signing_key();
    let receiver_public_key = KagemushaDevicePublicKeyV2::from_sec1_bytes(
        signing_key
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes(),
    )
    .expect("receiver public key");
    let request_id = [request_seed; 32];
    let recipient_opening = peer_split_recipient_opening_for_request_seed_v4(request_seed);
    let derivation_request = KagemushaRecipientOutputDerivationRequestV2 {
        chain_id: chain_id.clone(),
        asset: asset.clone(),
        amount: payment_amount,
        request_id,
    };
    let derivation_archive = norito::to_bytes(&derivation_request).expect("derivation request");
    let opening_archive = norito::to_bytes(&recipient_opening).expect("recipient opening");
    let derivation = kagemusha_recipient_output_derive_v2(&derivation_archive, &opening_archive)
        .expect("recipient output derivation");
    let payload = KagemushaRecipientPaymentRequestSigningPayloadV2 {
        chain_id: chain_id.clone(),
        asset: asset.clone(),
        amount: payment_amount,
        recipient: sample_account(receiver_seed.wrapping_add(3)),
        recipient_key_reference: iroha_data_model::offline::kagemusha_receiver_key_reference_v2(
            &receiver_public_key,
        )
        .expect("receiver key reference"),
        receiver_device_id: format!("peer-split-device-{receiver_seed}"),
        receiver_public_key,
        request_id,
        issued_at_ms,
        expires_at_ms,
        recipient_output: derivation.recipient_output,
        sender_output_prover_material: derivation.sender_output_prover_material,
    };
    let signature: p256::ecdsa::Signature =
        signing_key.sign(&payload.signing_bytes().expect("recipient signing bytes"));
    let signature = signature.normalize_s().unwrap_or(signature);
    iroha_data_model::offline::KagemushaRecipientPaymentRequestV2::from_signed_payload(
        payload,
        KagemushaDeviceSignatureV2::from_raw_bytes(signature.to_bytes().as_slice())
            .expect("low-S receiver signature"),
    )
    .expect("signed recipient request")
}

fn second_peer_split_input_v4(
    first: &iroha_data_model::offline::KagemushaRecursiveSpendBundleV4,
    spend_key: [u8; 32],
) -> (
    iroha_data_model::offline::KagemushaRecursiveSpendBundleV4,
    KagemushaNoteOpeningV2,
) {
    let opening = KagemushaNoteOpeningV2 {
        spend_key,
        rho: [0xa2; 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"peer-split-second-input",
        ),
    };
    let amount =
        KagemushaScaledAmountV2::new(400, first.statement.asset_scale).expect("second amount");
    let mut bundle = first.clone();
    bundle.statement.current_note = derive_kagemusha_owned_note_v2(
        &bundle.statement.chain_id,
        &bundle.statement.asset,
        amount,
        &opening,
    )
    .expect("second current note");
    bundle.recursive_proof.public_statement_digest =
        bundle.statement.digest().expect("second statement digest");
    bundle
        .validate_public_binding()
        .expect("second bundle public binding");
    (bundle, opening)
}

fn output_membership_path_v4(leaf_index: u32, root: [u8; 32]) -> KagemushaConfidentialMerklePathV2 {
    let depth = iroha_data_model::offline::KAGEMUSHA_CONFIDENTIAL_TREE_DEPTH_V2;
    KagemushaConfidentialMerklePathV2 {
        siblings: vec![[0; 32]; depth],
        directions: (0..depth)
            .map(|level| ((leaf_index >> level) & 1) as u8)
            .collect(),
        root,
    }
}

fn output_membership_leaf_v4(
    leaf_index: u32,
    update_root: [u8; 32],
    final_root: [u8; 32],
) -> KagemushaOutputMembershipLeafPathsV4 {
    KagemushaOutputMembershipLeafPathsV4 {
        leaf_index,
        update_path: output_membership_path_v4(leaf_index, update_root),
        membership_path: output_membership_path_v4(leaf_index, final_root),
    }
}
