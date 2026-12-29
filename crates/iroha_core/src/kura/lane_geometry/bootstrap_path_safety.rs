// Bootstrap geometry path validation and synchronization helpers.

fn bootstrap_ensure_geometry_directory(store_root: &Path, directory: &Path) -> Result<()> {
    let relative = directory.strip_prefix(store_root).map_err(|_| {
        lane_geometry_journal_structure_error(
            store_root,
            ErrorKind::InvalidInput,
            "bootstrap geometry directory escapes the Kura store root",
        )
    })?;
    validate_relative_path(relative)?;
    let mut cursor = store_root.to_path_buf();
    for component in relative.components() {
        let parent = cursor.clone();
        let parent_before = fs::symlink_metadata(&parent).map_err(io_error_at(&parent))?;
        if parent_before.file_type().is_symlink() || !parent_before.is_dir() {
            return Err(io_error_kind_at(
                &parent,
                ErrorKind::InvalidData,
                "bootstrap geometry parent is not a non-symlink directory",
            ));
        }
        cursor.push(component.as_os_str());
        match fs::create_dir(&cursor) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Error::IO(error, cursor)),
        }
        if !bootstrap_validate_path_kind(store_root, &cursor, true)? {
            return Err(io_error_kind_at(
                &cursor,
                ErrorKind::NotFound,
                "bootstrap geometry directory disappeared after creation",
            ));
        }
        let parent_after = fs::symlink_metadata(&parent).map_err(io_error_at(&parent))?;
        if checked_geometry_file_identity(&parent_before, &parent)?
            != checked_geometry_file_identity(&parent_after, &parent)?
        {
            return Err(io_error_kind_at(
                &parent,
                ErrorKind::InvalidData,
                "bootstrap geometry parent changed during child creation",
            ));
        }
        sync_dir(&parent).map_err(|error| Error::IO(error, parent))?;
    }
    Ok(())
}

fn bootstrap_sync_geometry_path(store_root: &Path, path: &Path, directory: bool) -> Result<()> {
    let before = fs::symlink_metadata(path).map_err(io_error_at(&path))?;
    if !bootstrap_validate_path_kind(store_root, path, directory)? {
        return Err(io_error_kind_at(
            &path,
            ErrorKind::NotFound,
            "bootstrap geometry source is missing",
        ));
    }
    if directory {
        sync_dir(path).map_err(io_error_at(&path))?;
    } else {
        let file = File::open(path).map_err(io_error_at(&path))?;
        let opened = file.metadata().map_err(io_error_at(&path))?;
        if checked_geometry_file_identity(&before, path)?
            != checked_geometry_file_identity(&opened, path)?
        {
            return Err(io_error_kind_at(
                &path,
                ErrorKind::InvalidData,
                "bootstrap geometry file changed while opening",
            ));
        }
        file.sync_all().map_err(io_error_at(&path))?;
    }
    let after = fs::symlink_metadata(path).map_err(io_error_at(&path))?;
    if checked_geometry_file_identity(&before, path)?
        != checked_geometry_file_identity(&after, path)?
    {
        return Err(io_error_kind_at(
            &path,
            ErrorKind::InvalidData,
            "bootstrap geometry path changed while synchronizing",
        ));
    }
    Ok(())
}

fn bootstrap_open_geometry_parent(store_root: &Path, parent: &Path) -> Result<File> {
    if !bootstrap_validate_path_kind(store_root, parent, true)? {
        return Err(io_error_kind_at(
            &parent,
            ErrorKind::NotFound,
            "bootstrap geometry parent is missing",
        ));
    }
    let before = fs::symlink_metadata(parent).map_err(io_error_at(&parent))?;
    let directory = File::open(parent).map_err(io_error_at(&parent))?;
    let opened = directory.metadata().map_err(io_error_at(&parent))?;
    let after = fs::symlink_metadata(parent).map_err(io_error_at(&parent))?;
    if before.file_type().is_symlink()
        || !before.is_dir()
        || checked_geometry_file_identity(&before, parent)?
            != checked_geometry_file_identity(&opened, parent)?
        || checked_geometry_file_identity(&before, parent)?
            != checked_geometry_file_identity(&after, parent)?
        || !bootstrap_validate_path_kind(store_root, parent, true)?
    {
        return Err(io_error_kind_at(
            &parent,
            ErrorKind::InvalidData,
            "bootstrap geometry parent changed while being opened",
        ));
    }
    Ok(directory)
}
