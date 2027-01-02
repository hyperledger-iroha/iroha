//! Long-running, owner-supervised selection over retained or staged public proofs.
//! The line protocol carries no policy, path, decoded row, key or signing payload.
use super::*;
use std::io::{BufRead, Read as _};

#[derive(Args)]
pub(in crate::stock_operator) struct Stream {
    #[arg(long)]
    policy: PathBuf,
    #[arg(long)]
    export: PathBuf,
    /// Read PQ decisions from this export's archive/ instead. Genesis, local
    /// votes and retained session rows still come from --export.
    #[arg(long, value_name = "DIR")]
    decision_export: Option<PathBuf>,
    /// Read only staged session-<hex>-<20-digit-height>.norito proofs from this
    /// directory. Each proof must match the independently verified archive.
    #[arg(long)]
    rows: Option<PathBuf>,
    #[command(subcommand)]
    mode: Mode,
}

#[derive(Subcommand)]
enum Mode {
    /// Sign with this validator's own separately provisioned witness key.
    Witness {
        #[arg(long)]
        home: PathBuf,
    },
    /// Assemble observations as a public operator. No signing material required.
    Publish {
        #[arg(long)]
        mirror: PathBuf,
        #[arg(long, required = true)]
        responses: Vec<PathBuf>,
    },
}

impl Stream {
    pub(in crate::stock_operator) fn run(self) -> Result<()> {
        self.process(std::io::stdin().lock(), std::io::stdout().lock())
    }

    // A stream has one policy and one role for its entire lifetime. Cold
    // startup always authenticates genesis. Multiple sessions at the same
    // height reuse the identical verified execution, including the local vote.
    pub(in crate::stock_operator) fn process(
        self,
        mut input: impl BufRead,
        mut output: impl std::io::Write,
    ) -> Result<()> {
        let policy = commissioning::policy(&self.policy)?;
        let local = match &self.mode {
            Mode::Witness { home } => Some(signer(&policy, home)?),
            Mode::Publish { responses, .. } => {
                ensure!(
                    (1..=31).contains(&responses.len()),
                    "invalid witness directory count"
                );
                None
            }
        };
        let mut retained: Option<Tip> = None;
        while let Some((height, session)) = next(&mut input)? {
            let read = Read {
                source: Prefix {
                    policy: self.policy.clone(),
                    export: self.export.clone(),
                    decision_export: self.decision_export.clone(),
                    height,
                },
                session,
                // A Torii reader can stage a fresh proof for an unchanged
                // session outside validator storage. Inputs select only the
                // fixed file name, never a path or an alternate trust root.
                row: self.rows.as_ref().map(|dir| {
                    dir.join(format!(
                        "session-{}-{height:020}.norito",
                        hex::encode(session.as_ref())
                    ))
                }),
            };
            // Release ownership between requests for other observation
            // publishers. Receipt verification uses only immutable inputs.
            let mirror = match &self.mode {
                Mode::Publish { mirror, .. } => Some(Mirror::open(mirror, policy.network)?),
                Mode::Witness { .. } => None,
            };
            if retained
                .as_ref()
                .is_none_or(|tip| tip.block.height() != height)
            {
                retained = Some(replay(
                    &read.source,
                    &policy,
                    local.as_ref().map(|(slot, _)| *slot),
                    mirror.as_ref(),
                    retained.take(),
                )?);
            }
            let tip = retained
                .as_ref()
                .ok_or_else(|| eyre!("no retained decision"))?;
            let result = match (&self.mode, &local, &mirror) {
                (Mode::Witness { .. }, Some((slot, custody)), None) => {
                    attest(&read, &policy, tip, *slot, custody)
                }
                (Mode::Publish { responses, .. }, None, Some(mirror)) => {
                    assemble(&read, &policy, tip, responses, mirror)
                }
                _ => return Err(eyre!("invalid Stock stream role")),
            };
            drop(mirror);
            // A caller can retry the same selection after replicas catch up.
            // Bad evidence for one session cannot starve other sessions.
            let status = match result {
                Ok(()) => "published",
                Err(error) => {
                    eprintln!("Stock selection refused at {height}: {error:#}");
                    "refused"
                }
            };
            writeln!(
                output,
                "{status} {height} {}",
                hex::encode(session.as_ref())
            )?;
            output.flush()?;
        }
        Ok(())
    }
}

fn next(input: &mut impl BufRead) -> Result<Option<(u64, Hash)>> {
    let mut bytes = Vec::new();
    if input.take(87).read_until(b'\n', &mut bytes)? == 0 {
        return Ok(None);
    }
    let (height, session) = std::str::from_utf8(&bytes)?
        .strip_suffix('\n')
        .and_then(|text| text.split_once(' '))
        .ok_or_else(|| eyre!("expected HEIGHT SESSION_HEX and newline"))?;
    let value = height.parse::<u64>()?;
    ensure!(
        value >= 2 && height == value.to_string(),
        "noncanonical Stock height"
    );
    Ok(Some((
        value,
        parse_hash(session).map_err(eyre::Report::msg)?,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_has_no_path_or_unbounded_fields() {
        let hex = "ab".repeat(32);
        assert!(
            next(&mut format!("2 {hex}\n").as_bytes())
                .unwrap()
                .is_some()
        );
        assert!(
            next(&mut format!("{} {hex}\n", u64::MAX).as_bytes())
                .unwrap()
                .is_some()
        );
        for bad in [
            format!("02 {hex}\n"),
            format!("2 {hex}"),
            format!("1 {hex}\n"),
            format!("2 {hex} {hex}\n"),
            "2 ../../file\n".to_owned(),
        ] {
            assert!(next(&mut bad.as_bytes()).is_err());
        }
    }
}
