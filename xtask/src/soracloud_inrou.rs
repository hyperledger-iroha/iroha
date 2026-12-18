//! Run the same Inrou guest checks as the SoraCloud readiness profiles.

use std::{error::Error, process::Command};

pub enum CommandMode {
    Portable,
}

pub fn run(mode: CommandMode) -> Result<(), Box<dyn Error>> {
    let status = smoke_command(mode).status()?;
    if !status.success() {
        return Err(format!("Inrou smoke failed with status {status}").into());
    }
    Ok(())
}

fn smoke_command(mode: CommandMode) -> Command {
    let mut command = Command::new("python3");
    command.arg(crate::workspace_root().join("scripts/ci/run_soracloud_test_gate.py"));
    match mode {
        CommandMode::Portable => command.arg("--portable-smoke"),
    };
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_smoke_uses_the_shared_guest_gate() {
        let command = smoke_command(CommandMode::Portable);
        assert_eq!(command.get_program(), "python3");
        let mut args = command.get_args();
        let script = crate::workspace_root().join("scripts/ci/run_soracloud_test_gate.py");
        assert!(script.is_file());
        assert_eq!(args.next(), Some(script.as_os_str()));
        assert_eq!(args.next().unwrap(), "--portable-smoke");
        assert!(args.next().is_none());
    }
}
