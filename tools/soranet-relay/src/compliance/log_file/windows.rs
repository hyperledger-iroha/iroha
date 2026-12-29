//! NTFS compliance journals. Keep the private parent and every mutable original alive
//! across native renames. A retry must never append to an already rotated file.
use super::{
    ComplianceConfig, ComplianceError, LogFile, SPOOL_NAME_ATTEMPTS, Spool, UNFINISHED_PREFIX,
    failed, has_torn_record,
};
use crate::config::open_trusted_private_directory;
use iroha_fs::{FileSnapshot, OwnerDirectory, PrivateDirectory, PublishMode, RetainedFile};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Seek as _, SeekFrom, Write as _},
    path::Path,
};

#[derive(Debug)]
pub(super) struct Custody {
    private: PrivateDirectory,
    owner: OwnerDirectory,
    position: Position,
    /// Deny a second writer even between renaming the current log and recreating it.
    _writer: File,
}

#[derive(Debug)]
enum Position {
    Active,
    /// The original is durable at backup 1. Only creation of the new log remains.
    Rotated,
    /// A native transition occurred but its durability or custody could not be verified.
    /// Retain the originals and refuse further actions until the operator restarts the relay.
    Uncertain {
        _originals: Vec<File>,
    },
}

fn parents(path: &Path, purpose: &str) -> io::Result<(PrivateDirectory, OwnerDirectory)> {
    let private = open_trusted_private_directory(path, purpose)?;
    let owner = OwnerDirectory::open(private.path())?;
    if owner.identity()? != private.identity()? {
        return Err(io::Error::other(
            "compliance directory changed while opening",
        ));
    }
    Ok((private, owner))
}

impl Custody {
    fn check(&self, name: &OsStr, file: &File) -> io::Result<()> {
        self.private.revalidate()?;
        FileSnapshot::private_journal(file)?;
        self.owner.require_same_lock(name, file)?;
        self.private.revalidate()
    }

    fn create(&mut self, name: &OsStr) -> io::Result<File> {
        let mut original = None;
        let created = self
            .owner
            .create_private_journal_into(name, &mut original)
            .and_then(|()| self.check(name, original.as_ref().expect("created journal")));
        if let Err(error) = created {
            if let Some(file) = original {
                self.position = Position::Uncertain {
                    _originals: vec![file],
                };
            }
            return Err(error);
        }
        Ok(original.expect("created journal"))
    }
}

impl LogFile {
    pub(super) fn open_native(
        config: &ComplianceConfig,
        path: &Path,
    ) -> Result<Self, ComplianceError> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(ComplianceError::Config(
                "compliance log must name a file".to_owned(),
            ));
        };
        let failure = |error| failed(path, error);
        let (private, owner) = parents(parent, "compliance log").map_err(failure)?;
        // The private lock handle denies delete sharing. Hold it across spool
        // recovery, rotation, retries and even uncertain publication outcomes.
        let mut lock_name = name.to_owned();
        lock_name.push(".lock");
        let writer = owner.open_lock(&lock_name).map_err(failure)?;
        writer.try_lock().map_err(|error| failure(error.into()))?;
        owner
            .require_same_lock(&lock_name, &writer)
            .map_err(failure)?;
        let spool = config
            .pipeline_spool_dir()
            .map(|directory| Spool::open(directory, &private, name))
            .transpose()?;
        let mut custody = Custody {
            private,
            owner,
            position: Position::Active,
            _writer: writer,
        };
        let mut file = match custody
            .owner
            .open_private_journal_optional(name)
            .map_err(failure)?
        {
            Some(file) => file,
            None => custody.create(name).map_err(failure)?,
        };
        let length = file.metadata().map_err(failure)?.len();
        let torn = has_torn_record(&mut file, length).map_err(failure)?;
        custody.check(name, &file).map_err(failure)?;
        Ok(Self {
            path: path.to_owned(),
            file,
            length,
            torn,
            max_bytes: config.max_log_bytes,
            max_backups: config.max_backup_files,
            spool,
            custody,
        })
    }

    pub(super) fn write(&mut self, lines: &str) -> Result<(), ComplianceError> {
        if lines.is_empty() {
            return Ok(());
        }
        let name = self.path.file_name().expect("validated log name");
        let failure = |error| failed(&self.path, error);
        self.custody.check(name, &self.file).map_err(failure)?;
        // The mutable original excludes other writers and allows rollback. Anchor every
        // append explicitly, including the first one after an unsuccessful write.
        if self.file.seek(SeekFrom::End(0)).map_err(failure)? != self.length {
            return Err(failure(io::Error::other("compliance log length changed")));
        }
        let result = (|| {
            if self.torn {
                self.file.write_all(b"\n")?;
            }
            self.file.write_all(lines.as_bytes())?;
            self.file.sync_all()?;
            self.custody.check(name, &self.file)?;
            Ok(self.file.metadata()?.len())
        })();
        match result {
            Ok(length) => {
                self.length = length;
                self.torn = false;
                Ok(())
            }
            Err(error) => {
                self.torn |= self
                    .file
                    .set_len(self.length)
                    .and_then(|()| self.file.sync_all())
                    .is_err();
                Err(failure(error))
            }
        }
    }

    pub(super) fn rotate(&mut self) -> Result<(), ComplianceError> {
        self.shift_backups()?;
        self.finish_rotation()
    }

    pub(super) fn finish_rotation(&mut self) -> Result<(), ComplianceError> {
        match self.custody.position {
            Position::Active => return Ok(()),
            Position::Uncertain { .. } => {
                return Err(failed(
                    &self.path,
                    io::Error::other("compliance rotation requires recovery"),
                ));
            }
            Position::Rotated => {}
        }
        let backup = self.backup_path(1);
        self.custody
            .check(backup.file_name().expect("backup name"), &self.file)
            .map_err(|source| failed(&backup, source))?;
        let name = self.path.file_name().expect("validated log name");
        self.file = self
            .custody
            .create(name)
            .map_err(|source| failed(&self.path, source))?;
        self.length = 0;
        self.torn = false;
        self.custody.position = Position::Active;
        Ok(())
    }

    /// Admit the contiguous prefix before moving anything. An interrupted rotation leaves
    /// a hole, so the already shifted suffix must remain untouched.
    pub(super) fn shift_backups(&mut self) -> Result<(), ComplianceError> {
        let mut backups = Vec::new();
        let name = self.path.file_name().expect("validated log name");
        self.custody
            .check(name, &self.file)
            .map_err(|error| failed(&self.path, error))?;
        let mut last = 1;
        loop {
            let path = self.backup_path(last);
            let Some(original) = self
                .custody
                .owner
                .open_private_journal_optional(path.file_name().expect("backup name"))
                .map_err(|error| failed(&path, error))?
            else {
                break;
            };
            backups.push(original);
            if last == self.max_backups {
                break;
            }
            last += 1;
        }
        for index in (1..=last).rev() {
            let (from, file) = if index == 1 {
                (self.path.clone(), &self.file)
            } else {
                (
                    self.backup_path(index - 1),
                    &backups[usize::from(index) - 2],
                )
            };
            let to = self.backup_path(index);
            let destination = to.file_name().expect("backup name");
            // Only the very last slot can have a predecessor. Every later move fills
            // a hole left by the preceding move.
            let predecessor = if index == last {
                backups.get(usize::from(last) - 1)
            } else {
                None
            };
            let mut published = false;
            let result = self
                .custody
                .owner
                .publish_private_journal_observed(
                    from.file_name().expect("log or backup name"),
                    destination,
                    file,
                    predecessor,
                    &mut published,
                    |_| Ok(()),
                )
                .and_then(|()| {
                    self.custody.owner.sync()?;
                    self.custody.check(destination, file)?;
                    if let Some(previous) = predecessor {
                        self.custody
                            .owner
                            .require_retired_private_journal(previous)?;
                    }
                    Ok(())
                });
            if let Err(error) = result {
                if published {
                    self.custody.position = Position::Uncertain {
                        _originals: backups,
                    };
                }
                return Err(failed(&to, error));
            }
            if predecessor.is_some() {
                drop(backups.pop());
            }
        }
        self.custody.position = Position::Rotated;
        Ok(())
    }
}

/// A stage that is never removed by path alone. After publication the retained writer
/// also refuses to discard the visible file, even if the final custody check failed.
pub(super) struct Stage {
    name: String,
    writer: Option<RetainedFile>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(file) = self.writer.take() {
            // If this fails the unfinished prefix is reconciled at next startup.
            let _ = file.remove_custody_file(&self.name);
        }
    }
}

impl Spool {
    fn open(
        path: &Path,
        log_parent: &PrivateDirectory,
        log: &OsStr,
    ) -> Result<Self, ComplianceError> {
        let failure = |error| failed(path, error);
        let (parent, owner) = parents(path, "compliance spool").map_err(failure)?;
        if parent.identity().map_err(failure)? == log_parent.identity().map_err(failure)?
            && log
                .as_encoded_bytes()
                .get(..UNFINISHED_PREFIX.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(UNFINISHED_PREFIX.as_bytes()))
        {
            return Err(ComplianceError::Config(
                "compliance log collides with unfinished spool names".to_owned(),
            ));
        }
        // Visit through the retained directory. Never unlink a reparse point, alias or
        // file whose current custody does not match an abandoned private writer.
        owner
            .visit_entries(|name| {
                if name
                    .as_encoded_bytes()
                    .starts_with(UNFINISHED_PREFIX.as_bytes())
                {
                    parent.remove_custody_file(name)?;
                }
                Ok(())
            })
            .map_err(failure)?;
        parent.sync().map_err(failure)?;
        Ok(Self {
            directory: path.to_owned(),
            last_name: 0,
            parent,
        })
    }

    pub(super) fn prepare(&self, record: &str) -> Result<Stage, ComplianceError> {
        let failure = |error| failed(&self.directory, error);
        let name = format!("{UNFINISHED_PREFIX}{:032x}", rand::random::<u128>());
        let writer = self.parent.create_custody_writer(&name).map_err(failure)?;
        let mut stage = Stage {
            name,
            writer: Some(writer),
        };
        let file = stage.writer.as_mut().expect("new spool writer");
        file.file_mut()
            .write_all(record.as_bytes())
            .and_then(|()| file.file().sync_all())
            .and_then(|()| file.revalidate())
            .map_err(failure)?;
        Ok(stage)
    }

    pub(super) fn publish(&mut self, files: Vec<Stage>) -> Result<(), ComplianceError> {
        for mut stage in files {
            let mut attempts = 0;
            loop {
                let name = self.next_name();
                let file = stage.writer.as_mut().expect("unpublished spool writer");
                match file.rename_custody_file(&stage.name, &name, PublishMode::CreateNew) {
                    Ok(()) => {
                        drop(stage.writer.take());
                        break;
                    }
                    Err(error)
                        if error.kind() == io::ErrorKind::AlreadyExists
                            && attempts < SPOOL_NAME_ATTEMPTS =>
                    {
                        attempts += 1
                    }
                    Err(error) => return Err(failed(&self.directory.join(name), error)),
                }
            }
        }
        self.parent
            .sync()
            .map_err(|error| failed(&self.directory, error))
    }
}
