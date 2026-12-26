//! Start the Inrou guest qualification of a source checkout.

use std::{ffi::OsString, os::unix::process::CommandExt as _, path::PathBuf, process::Command};

use eyre::{Result, WrapErr as _, ensure};

/// The one implementation of the qualification, relative to the checkout.
const HARNESS: &str = "scripts/inrou_guest_qualification.py";

/// Qualify real Inrou guests on this Linux/KVM host.
///
/// `scripts/inrou_guest_qualification.py` of the checkout does all the work and defines every
/// argument after `--source-root`.
#[derive(clap::Args, Debug)]
pub struct InrouGuestQualification {
    /// Iroha source checkout that holds the harness. This option comes first.
    #[arg(long, value_name = "CHECKOUT")]
    source_root: PathBuf,
    /// Arguments of the harness, passed on unchanged.
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGUMENT"
    )]
    arguments: Vec<OsString>,
}

impl InrouGuestQualification {
    /// Let the harness take the place of this process.
    ///
    /// A signal then reaches its teardown, and its exit status is the status of this command.
    /// This returns only if the harness did not start.
    pub(crate) fn exec(&self) -> Result<()> {
        Err(self.command()?.exec()).wrap_err("cannot start the Inrou guest qualification")
    }

    fn command(&self) -> Result<Command> {
        let harness = self.source_root.join(HARNESS);
        ensure!(
            harness.is_file(),
            "`{}` is not an Iroha source checkout: it has no `{HARNESS}`",
            self.source_root.display()
        );
        let mut command = Command::new("python3");
        command.arg(harness).args(&self.arguments);
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::*;

    #[derive(clap::Parser, Debug)]
    struct Cli {
        #[command(flatten)]
        qualification: InrouGuestQualification,
        #[arg(long, global = true)]
        output_format: Option<String>,
    }

    fn checkout(harness: &str) -> Result<tempfile::TempDir> {
        let root = tempfile::tempdir()?;
        std::fs::create_dir(root.path().join("scripts"))?;
        std::fs::write(root.path().join(HARNESS), harness)?;
        Ok(root)
    }

    #[test]
    fn every_argument_after_the_checkout_belongs_to_the_harness() -> Result<()> {
        let root = checkout("")?;
        let arguments = [
            "--guest-assets-dir",
            "a b",
            "--evidence=e.json",
            "--output-format",
            "--help",
            "--",
            "--source-root",
            "",
        ]
        .map(OsString::from);
        let line = [
            OsString::from("iroha"),
            OsString::from("--source-root"),
            OsString::from(root.path()),
        ];
        let parsed = Cli::try_parse_from(line.into_iter().chain(arguments.clone()))?;
        assert_eq!(parsed.output_format, None);
        let command = parsed.qualification.command()?;
        assert_eq!(command.get_program(), "python3");
        let mut passed = command.get_args();
        assert_eq!(
            passed.next(),
            Some(root.path().join(HARNESS).as_os_str()),
            "the harness of the named checkout runs"
        );
        assert!(passed.eq(arguments.iter().map(OsString::as_os_str)));
        Ok(())
    }

    #[test]
    fn a_directory_without_the_harness_is_refused() -> Result<()> {
        let root = tempfile::tempdir()?;
        let qualification = InrouGuestQualification {
            source_root: root.path().to_owned(),
            arguments: Vec::new(),
        };
        let error = qualification.exec().expect_err("nothing may start");
        assert!(error.to_string().contains("not an Iroha source checkout"));
        Ok(())
    }

    #[test]
    fn the_harness_takes_the_place_of_the_command() -> Result<()> {
        const CHILD: &str = "IROHA_TEST_GUEST_QUALIFICATION_CHECKOUT";
        if let Some(source_root) = std::env::var_os(CHILD) {
            let result = InrouGuestQualification {
                source_root: source_root.into(),
                arguments: vec!["--evidence".into(), "a b".into()],
            }
            .exec();
            panic!("the harness did not start: {result:?}");
        }
        let root = checkout("import sys\nprint(sys.argv[1:])\nsys.exit(130)\n")?;
        let (_, module) = module_path!()
            .split_once("::")
            .expect("tests are inside a crate");
        let output = Command::new(std::env::current_exe()?)
            .args(["--exact", "--nocapture"])
            .arg(format!(
                "{module}::the_harness_takes_the_place_of_the_command"
            ))
            .env(CHILD, root.path())
            .output()?;
        assert_eq!(output.status.code(), Some(130));
        assert!(String::from_utf8(output.stdout)?.contains("['--evidence', 'a b']\n"));
        Ok(())
    }
}
