//! The folders of the lane manifests: their copy with the new addresses, and the check that a
//! finished file names the right one.
//!
//! The four seats share one policy file, and that file holds one path. So there is one new
//! folder with the same absolute path for all seats. The first run writes it. A run for another
//! seat compares its own manifests with the folder that is there and never changes it.
//!
//! The node reads `nexus.registry.manifest_directory` first and `nexus.registry.cache_directory`
//! second, and a manifest of the second replaces that of the first. In the template of the old
//! release both name one folder. So both settings are always looked at together.

use super::*;
use sha2::{Digest as _, Sha256};
use std::cell::RefCell;

/// How a file is read, and what was done for it.
#[derive(Default)]
pub(in super::super) struct Renewal<'a> {
    /// The converter's table, for a file of the old release.
    pub(in super::super) addresses: Option<Addresses>,
    /// The new folder for the lane manifests with the new addresses.
    pub(in super::super) manifests: Option<&'a Path>,
    /// One line for each setting that must get another folder.
    pub(in super::super) done: RefCell<Vec<String>>,
}

/// A folder that holds exactly the lane manifests with the new addresses.
#[derive(Clone)]
struct Renewed {
    folder: PathBuf,
    /// `written`, or `same` if it was there.
    state: &'static str,
    digest: String,
}

/// Point the settings at the new folder, which has the new addresses. The node of this release
/// takes a manifest with an old address for an invalid one, and does not start if a governed
/// lane then has none. `finished` says that `seat-config` has written the file.
// Paths and names are escaped on purpose, so that none can add a line.
#[allow(clippy::unnecessary_debug_formatting)]
pub(super) fn renew(nexus: &mut Nexus, renewal: &Renewal<'_>, finished: bool) -> io::Result<()> {
    let mut known: Vec<(PathBuf, Renewed)> = Vec::new();
    for (name, ending, folder) in [
        (
            "nexus.registry.manifest_directory",
            "",
            &mut nexus.registry.manifest_directory,
        ),
        (
            "nexus.registry.cache_directory",
            ".cache",
            &mut nexus.registry.cache_directory,
        ),
    ] {
        // The node reads nothing in a folder that is not there.
        let Some(folder) = folder.as_mut().filter(|folder| folder.is_dir()) else {
            continue;
        };
        let of_folder = |reason: io::Error| io::Error::other(format!("{name}: {reason}"));
        let files = accounts::manifests(folder).map_err(of_folder)?;
        let (Some(addresses), Some(target)) = (&renewal.addresses, renewal.manifests) else {
            let old = |text: &String| !accounts::old_words(text).is_empty();
            if files.values().flatten().any(old) {
                return Err(of_folder(refused(if finished {
                    "a lane manifest there has an address of the old release; this setting must name the new folder, so correct policy.toml"
                } else {
                    "a lane manifest has an address of the old release; give --addresses and --renewed-manifests"
                })));
            }
            continue;
        };
        if files.is_empty() {
            continue;
        }
        let shared = known.iter().find(|(from, _)| *from == *folder);
        let renewed = if let Some((_, renewed)) = shared {
            renewed.clone()
        } else {
            let mut target = target.as_os_str().to_owned();
            target.push(ending);
            let renewed = copy(&files, addresses, Path::new(&target)).map_err(of_folder)?;
            known.push((folder.clone(), renewed.clone()));
            renewed
        };
        let mut done = renewal.done.borrow_mut();
        done.push(format!(
            "renewed {name} -> {:?} ({}, sha256 {})",
            renewed.folder, renewed.state, renewed.digest
        ));
        for (file, text) in &files {
            if text
                .as_deref()
                .is_some_and(|text| addresses.has_stranger(text))
            {
                done.push(format!("not-in-table {name}/{file:?}"));
            }
        }
        *folder = renewed.folder;
    }
    Ok(())
}

/// Write these lane manifests with the new addresses to a new folder. If it is there, require
/// that it holds exactly them.
fn copy(
    files: &BTreeMap<String, Option<String>>,
    addresses: &Addresses,
    target: &Path,
) -> io::Result<Renewed> {
    let mut new = Vec::new();
    for (name, text) in files {
        let text = text
            .as_deref()
            .ok_or_else(|| refused("it is a link, too large or no text"))
            .and_then(|text| addresses.convert_manifest(text))
            .map_err(|reason| io::Error::other(format!("the manifest {name:?}: {reason}")))?;
        new.push((name.as_str(), text));
    }
    let new: Vec<_> = new
        .iter()
        .map(|(name, text)| (*name, text.as_bytes()))
        .collect();
    let of_target = about("the new folder", target);
    let state = if fs::symlink_metadata(target).is_ok() {
        require_same(target, &new).map_err(&of_target)?;
        "same"
    } else {
        let (parent, name) = locate(target).map_err(&of_target)?;
        parent
            .publish_private_child(name, &new)
            .map_err(&of_target)?;
        "written"
    };
    Ok(Renewed {
        folder: fs::canonicalize(target)?,
        state,
        digest: digest(&new),
    })
}

/// Require that a folder that is there holds exactly these files, byte for byte.
fn require_same(target: &Path, new: &[(&str, &[u8])]) -> io::Result<()> {
    if !fs::symlink_metadata(target)?.is_dir() {
        return Err(refused("it is there and is no folder"));
    }
    let entries = fs::read_dir(target)?.count();
    let found = accounts::manifests(target)?;
    let same = |(name, text): &(&str, &[u8])| {
        let found = found.get(*name).and_then(Option::as_deref);
        found.is_some_and(|found| found.as_bytes() == *text)
    };
    if entries == new.len() && new.iter().all(same) {
        return Ok(());
    }
    Err(refused(
        "it is there and does not hold exactly the manifests of this seat with the new addresses, or this user cannot read them; nothing was changed there; find out which seat differs before any other step",
    ))
}

/// The SHA-256 of the list that `sha256sum` writes for these files in the order of their names.
/// So a person can compute it with the command of [`check_folders`].
fn digest(files: &[(&str, &[u8])]) -> String {
    let mut list = Sha256::new();
    for (name, text) in files {
        list.update(format!("{}  {name}\n", hex::encode(Sha256::digest(text))));
    }
    hex::encode(list.finalize())
}

/// Look at the folders for lane manifests that a finished file names, before it replaces a
/// seat's file. `given` is the output of `policy-sections` for the old file of the same seat.
/// Returns what a person must know of the folders.
///
/// # Errors
/// Refuses a folder that is not named by its absolute path, that is not there, or that has an
/// address of the old release, and a file that gives other digests than the old one gave.
pub(in super::super) fn check_folders(
    path: &Path,
    finished: &toml::Table,
    given: Option<&Path>,
) -> io::Result<Vec<String>> {
    let registry = node_view(path, finished, &POLICIES)?.nexus.registry;
    let mut folders: Vec<(PathBuf, Vec<&str>)> = Vec::new();
    for (name, folder) in [
        (
            "nexus.registry.manifest_directory",
            registry.manifest_directory,
        ),
        ("nexus.registry.cache_directory", registry.cache_directory),
    ] {
        let Some(folder) = folder else { continue };
        if !folder.is_absolute() {
            return Err(io::Error::other(format!(
                "{name} is no absolute path; all seats read one folder, so policy.toml must name it by its absolute path"
            )));
        }
        match folders.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, names)) => names.push(name),
            None => folders.push((folder, vec![name])),
        }
    }
    let Some(given) = given else {
        if folders.is_empty() {
            return Ok(Vec::new());
        }
        return Err(refused(
            "the policy file names a folder for lane manifests; name what policy-sections printed for this seat's old file with --sections",
        ));
    };
    let mut said = Vec::new();
    for (folder, names) in &folders {
        said.extend(describe_folder(&names.join(" and "), folder)?);
    }

    let given = read_output(given)?;
    let expected = parse_output(&given).ok_or_else(foreign)?;
    // The compliance folder may be relative. The path is escaped there, and one that needs an
    // escape is not guessed.
    let start = Some(expected.start.trim_matches('"'))
        .filter(|start| expected.start != UNUSED && !start.contains('\\'))
        .map(Path::new);
    let (now, _) = describe_table(path, finished, start, expected.build, &Renewal::default())?;
    if parse_output(&now).is_none_or(|now| now.seat != expected.seat) {
        return Err(refused("the output of --sections belongs to another seat"));
    }
    let names = differing(&[given.clone(), now])?;
    if !names.is_empty() {
        return Err(io::Error::other(format!(
            "the finished file gives another digest than --sections has for {}; correct policy.toml",
            names.join(", ")
        )));
    }
    Ok(said)
}

/// What a person must know of a folder that the node will read. `names` are its settings.
// The path is escaped on purpose, so that it cannot add a line.
#[allow(clippy::unnecessary_debug_formatting)]
fn describe_folder(names: &str, folder: &Path) -> io::Result<Vec<String>> {
    let of_folder = |reason: io::Error| {
        io::Error::other(format!(
            "{names}: this user cannot read the folder, or it is not there ({reason}); policy.toml must name the new folder"
        ))
    };
    let files = accounts::manifests(folder).map_err(of_folder)?;
    let mut contents = Vec::new();
    let mut rights = BTreeSet::new();
    for (name, text) in &files {
        let text = text
            .as_deref()
            .ok_or_else(|| of_folder(refused("a manifest is a link, too large or no text")))?;
        contents.push((name.as_str(), text.as_bytes()));
        rights.insert(owner_and_mode(&folder.join(name)).map_err(of_folder)?);
    }
    let digest = digest(&contents);
    let rights: Vec<_> = rights.into_iter().collect();
    let mut said = vec![format!(
        "MANIFESTS: {folder:?} of {names} has {} manifests, sha256 {digest}. The folder: {}. The manifests: {}",
        files.len(),
        owner_and_mode(folder).map_err(of_folder)?,
        if rights.is_empty() {
            "none".to_owned()
        } else {
            rights.join(", ")
        }
    )];
    if !files.is_empty() {
        said.push(format!(
            "MANIFESTS-USER: This command does not know the user of the node. That user must be able to read this folder, or the node does not start. Test it as that user, with the name of the user in place of USER: {}. The answer must begin with {digest}",
            reading_test(folder).map_err(of_folder)?
        ));
    }
    Ok(said)
}

/// The command with which a person reads all manifests of a folder as another user. It prints
/// [`digest`].
fn reading_test(folder: &Path) -> io::Result<String> {
    let folder = folder
        .to_str()
        .filter(|folder| !folder.chars().any(char::is_control))
        .ok_or_else(|| refused("its path cannot be written into a command"))?
        .replace('\'', r"'\''");
    Ok(format!(
        "sudo -u USER sh -c 'export LC_ALL=C; cd \"$1\" && sha256sum -- *.json | sha256sum' sh '{folder}'"
    ))
}

#[cfg(unix)]
fn owner_and_mode(path: &Path) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt as _;
    let file = fs::metadata(path)?;
    Ok(format!(
        "owner {}, group {}, mode {:03o}",
        file.uid(),
        file.gid(),
        file.mode() & 0o7777
    ))
}

#[cfg(not(unix))]
fn owner_and_mode(path: &Path) -> io::Result<String> {
    fs::metadata(path).map(|_| "owner and mode are not known on this system".to_owned())
}
