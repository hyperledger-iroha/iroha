//! Bounded execution of the host's root-custodied `iptables`.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr as _, bail, eyre};

use crate::{custody, require_time};

/// Largest accepted output of one command.
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(5);
const REAP_TIMEOUT: Duration = Duration::from_secs(1);

/// Runs one `iptables` invocation and returns its standard output.
pub trait Iptables {
    fn run(&mut self, arguments: &[String], deadline: Instant) -> Result<Vec<u8>>;
}

/// The first `iptables` at a standard system path whose lookup stays in root custody.
#[derive(Clone, Debug)]
pub struct HostIptables {
    program: PathBuf,
}

impl HostIptables {
    pub fn resolve() -> Result<Self> {
        [
            "/usr/sbin/iptables",
            "/sbin/iptables",
            "/usr/bin/iptables",
            "/bin/iptables",
        ]
        .into_iter()
        .find_map(|path| custody::admit_root_executable(Path::new(path)))
        .map(|program| Self { program })
        .ok_or_else(|| {
            eyre!(
                "Inrou owner firewall requires a root-owned iptables executable at /usr/sbin, /sbin, /usr/bin or /bin"
            )
        })
    }
}

impl Iptables for HostIptables {
    fn run(&mut self, arguments: &[String], deadline: Instant) -> Result<Vec<u8>> {
        // The admitted name can be replaced between two commands of one operation.
        custody::admit_root_executable(&self.program).ok_or_else(|| {
            eyre!(
                "iptables executable {} left root custody",
                self.program.display()
            )
        })?;
        let mut command = Command::new(&self.program);
        command.args(arguments);
        run_bounded(command, deadline)
            .wrap_err_with(|| format!("{} {}", self.program.display(), arguments.join(" ")))
    }
}

/// Run `command` with an empty environment, bounded output and a hard deadline.
fn run_bounded(mut command: Command, deadline: Instant) -> Result<Vec<u8>> {
    require_time(deadline)?;
    command
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().wrap_err("spawn host command")?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = match wait_until(&mut child, deadline) {
        Ok(Some(status)) => status,
        Ok(None) => {
            let reaped = terminate(&mut child);
            bail!("host command exceeded its deadline{reaped}");
        }
        Err(error) => {
            let reaped = terminate(&mut child);
            return Err(error).wrap_err_with(|| format!("poll host command{reaped}"));
        }
    };
    let collect = |output: mpsc::Receiver<std::io::Result<Vec<u8>>>, name: &str| {
        output
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| eyre!("host command kept its {name} open past the deadline"))?
            .wrap_err_with(|| format!("read host command {name}"))
    };
    let stdout = collect(stdout, "stdout")?;
    let stderr = collect(stderr, "stderr")?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr[..stderr.len().min(512)])
            .trim()
            .escape_debug()
            .to_string();
        bail!("host command failed with {status}: {detail}");
    }
    if stdout.len() > MAX_OUTPUT_BYTES {
        bail!("host command output exceeds its {MAX_OUTPUT_BYTES}-byte bound");
    }
    Ok(stdout)
}

/// Read one pipe on its own thread, so a full pipe can never stall the child.
fn drain(
    pipe: Option<impl std::io::Read + Send + 'static>,
) -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = pipe.map_or(Ok(0), |mut pipe| {
            let kept = (&mut pipe)
                .take(MAX_OUTPUT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            std::io::copy(&mut pipe, &mut std::io::sink())?;
            Ok(kept)
        });
        // The receiver is gone only when the command already failed.
        let _ = sender.send(read.map(|_| bytes));
    });
    receiver
}

fn wait_until(child: &mut Child, deadline: Instant) -> std::io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

fn terminate(child: &mut Child) -> String {
    let kill = child.kill().err();
    let reaped = wait_until(child, Instant::now() + REAP_TIMEOUT);
    match (kill, reaped) {
        (_, Ok(Some(_))) => String::new(),
        (Some(error), _) => format!("; terminating it also failed: {error}"),
        (None, Ok(None)) => "; it also outlived its reap deadline".to_owned(),
        (None, Err(error)) => format!("; reaping it also failed: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn commands_are_bounded_and_report_their_own_failure() {
        let soon = || Instant::now() + Duration::from_secs(30);
        assert_eq!(run_bounded(shell("printf ok"), soon()).unwrap(), b"ok");
        let failed = run_bounded(shell("echo reason >&2; exit 3"), soon()).unwrap_err();
        assert!(failed.to_string().contains("reason"), "{failed}");

        let started = Instant::now();
        let deadline = started + Duration::from_millis(100);
        let late = run_bounded(shell("exec /bin/sleep 60"), deadline).unwrap_err();
        assert!(late.to_string().contains("exceeded its deadline"), "{late}");
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(run_bounded(shell("printf ok"), Instant::now()).is_err());

        let script = format!("head -c {} /dev/zero", MAX_OUTPUT_BYTES + 2);
        let large = run_bounded(shell(&script), soon()).unwrap_err();
        assert!(large.to_string().contains("exceeds"), "{large}");
    }

    #[test]
    fn commands_do_not_inherit_the_supervisor_environment() {
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let deadline = Instant::now() + Duration::from_secs(30);
        let output = run_bounded(shell("printf %s \"${CARGO_MANIFEST_DIR-unset}\""), deadline);
        assert_eq!(output.unwrap(), b"unset");
    }
}
