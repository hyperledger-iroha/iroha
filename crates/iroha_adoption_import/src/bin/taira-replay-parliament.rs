//! Verify the two original decisions and their stored effects offline.
//! Takes two owner-only directories and an optional signed continuation.
//! Prints only non-identifying counters.

use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    process::ExitCode,
};

use iroha_adoption_import::taira_parliament::{Originals, replay};

#[cfg(unix)]
fn read_original(root: &Path, name: &str, size: u64) -> Option<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;

    let directory = root.symlink_metadata().ok()?;
    if !directory.is_dir()
        || directory.mode() & 0o7777 != 0o700
        || root.canonicalize().ok()? != root
    {
        return None;
    }
    let path = root.join(name);
    let before = path.symlink_metadata().ok()?;
    let valid = |meta: &fs::Metadata| {
        meta.is_file()
            && meta.len() == size
            && meta.nlink() == 1
            && meta.mode() & 0o7777 == 0o600
            && meta.uid() == directory.uid()
            && (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
                == (
                    before.dev(),
                    before.ino(),
                    before.ctime(),
                    before.ctime_nsec(),
                )
    };
    if !valid(&before) {
        return None;
    }
    let mut file = File::open(&path).ok()?;
    if !valid(&file.metadata().ok()?) {
        return None;
    }
    let mut bytes = Vec::new();
    (&mut file).take(size + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != size
        || !valid(&file.metadata().ok()?)
        || !valid(&path.symlink_metadata().ok()?)
    {
        return None;
    }
    Some(bytes)
}

#[cfg(not(unix))]
fn read_original(_: &Path, _: &str, _: u64) -> Option<Vec<u8>> {
    None
}

fn audit(root: &Path, tip: &Path, suffix: &[std::path::PathBuf]) -> Result<String, String> {
    let read = |file, size| {
        read_original(root, file, size)
            .ok_or_else(|| format!("expected a private regular original for {file}"))
    };
    let input = Originals {
        schedule: &read("plan.bin", 47_928)?,
        registration: &read("proposal-18071.bin", 448)?,
        activation: &read("proposal-21669.bin", 4_676)?,
        parliament: &read("rows.norito", 225_971)?,
        sccp: &read("sccp.norito", 87_751)?,
        destination: &read("destination.norito", 1_533)?,
        tip: &read_original(tip, "tip.norito", 236_981)
            .ok_or_else(|| "expected a private regular original for tip.norito".to_owned())?,
    };
    let result = replay(&input).map_err(|reason| reason.to_string())?;
    let wallet = read_original(tip, "immutable.norito", 482_086)
        .ok_or_else(|| "expected a private regular original for immutable.norito".to_owned())?;
    iroha_adoption_import::bpng::verify_immutable_wallet_records(&wallet)
        .map_err(|reason| reason.to_string())?;
    let mut report = format!("{} immutable_wallet_originals=2", result.summary());
    // The 22416 pair has six distinct selections. These cannot stand in
    // for another complete 26-position continuation or skip a height.
    let (suffix, donor) = match suffix {
        [_, _, _, policy, ton] => (&suffix[..3], Some((policy, ton))),
        dirs if dirs.len() <= 3 => (dirs, None),
        _ => return Err("expected both signed donor projections".to_owned()),
    };
    if !suffix.is_empty() {
        let mut next = Vec::new();
        for dir in suffix {
            let latest = read_original(dir, "tip.norito", 236_981)
                .ok_or_else(|| "expected the private continuation".to_owned())?;
            let retained = read_original(dir, "immutable.norito", 482_086)
                .ok_or_else(|| "expected the private wallet continuation".to_owned())?;
            next.push((latest, retained));
        }
        let mut responses = vec![(input.tip, wallet.as_slice())];
        responses.extend(next.iter().map(|(a, b)| (a.as_slice(), b.as_slice())));
        result
            .check_continuation(&responses)
            .map_err(|reason| reason.to_string())?;
        report.push_str(" continuation=22413 selected=26 unchanged=25 client_matches_suffix=true");
        use std::fmt::Write as _;
        write!(
            &mut report,
            " verified_through={} consecutive_advances={}",
            22412 + suffix.len(),
            suffix.len()
        )
        .expect("writing to a string cannot fail");
    }
    if let Some((policy, ton)) = donor {
        let selection = |dir, size| {
            read_original(dir, "selection.norito", size)
                .ok_or_else(|| "expected a private donor projection".to_owned())
        };
        result
            .check_donor_projections(&selection(policy, 43_185)?, &selection(ton, 16_372)?)
            .map_err(|reason| reason.to_string())?;
        report.push_str(" donor_height=22416 donor_positions=6 donor_bond_floor=1000000 donor_ton_sets=3 historical_policy_continuity=false");
    }
    Ok(report)
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect();
    if !matches!(args.len(), 2..=5 | 7) {
        eprintln!(
            "usage: taira-replay-parliament ORIGINALS DIR_22412 [DIR_22413 [DIR_22414 [DIR_22415 [POLICY_22416 TON_22416]]]] (absolute paths)"
        );
        return ExitCode::FAILURE;
    }
    iroha_data_model::account::address::set_chain_discriminant(369);
    match audit(&args[0], &args[1], &args[2..]) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("refused historical replay: {reason}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(unix, test))]
mod tests {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    use super::*;

    #[test]
    fn originals_must_be_private_regular_single_links_of_known_size() -> std::io::Result<()> {
        let temp = std::env::temp_dir().canonicalize()?;
        let dir = temp.join(format!("taira-parliament-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let path = dir.join("sample");
        fs::write(&path, [1, 2])?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        assert_eq!(read_original(&dir, "sample", 2), Some(vec![1, 2]));
        assert!(read_original(&dir, "sample", 1).is_none());
        assert!(read_original(&dir, "sample", 3).is_none());
        assert!(audit(&dir, &dir, &[]).is_err());
        symlink(&path, dir.join("symlink"))?;
        assert!(read_original(&dir, "symlink", 2).is_none());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(read_original(&dir, "sample", 2).is_none());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        fs::hard_link(&path, dir.join("second"))?;
        assert!(read_original(&dir, "sample", 2).is_none());
        fs::remove_file(dir.join("second"))?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        assert!(read_original(&dir, "sample", 2).is_none());
        fs::remove_dir_all(dir)
    }
}
