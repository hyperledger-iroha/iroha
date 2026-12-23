//! Start the one Inrou guest qualification that every entry point shares.

use std::{error::Error, process::Command};

/// Qualify real guests on this host with the caller's exact arguments.
pub fn run(arguments: &[String]) -> Result<(), Box<dyn Error>> {
    let status = qualification_command(arguments).status()?;
    if !status.success() {
        return Err(format!("Inrou guest qualification failed with {status}").into());
    }
    Ok(())
}

fn qualification_command(arguments: &[String]) -> Command {
    let mut command = Command::new("python3");
    command
        .arg(crate::workspace_root().join("scripts/inrou_guest_qualification.py"))
        .args(arguments);
    command
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn qualification_forwards_every_argument_to_the_shared_harness() {
        let arguments = ["--guest-assets-dir", "a b", "--evidence", "e.json"].map(str::to_owned);
        let command = qualification_command(&arguments);
        assert_eq!(command.get_program(), "python3");
        let mut args = command.get_args();
        let script = crate::workspace_root().join("scripts/inrou_guest_qualification.py");
        assert!(script.is_file());
        assert_eq!(args.next(), Some(script.as_os_str()));
        assert!(args.eq(arguments.iter().map(OsStr::new)));
    }
}
