//! Client-side progress for an idle Parliament schedule.

use std::{num::NonZeroU64, thread, time::Duration};

use eyre::{Result, ensure};
use iroha::{
    blocking::Client,
    data_model::{
        isi::{InstructionBox, Log},
        level::Level,
        transaction::{Executable, FeePaymentIntent},
    },
};
use iroha_model_base::metadata::Metadata;

use crate::{Run, RunContext, quote_and_sign_transaction};

#[derive(Debug, clap::Args)]
pub struct Keepalive {
    /// Stop once the committed height reaches this block.
    #[arg(long)]
    until_height: NonZeroU64,
    /// Minimum seconds between observations of an idle tip.
    #[arg(long, default_value = "1")]
    interval_secs: NonZeroU64,
}

/// Submit one ordinary signed log instruction and wait for application.
pub(super) fn pulse(client: &Client, fee: FeePaymentIntent, metadata: Metadata) -> Result<()> {
    let log = InstructionBox::from(Log::new(Level::INFO, "parliament keepalive".to_owned()));
    let executable = Executable::Instructions(vec![log].into());
    let (tx, _) = quote_and_sign_transaction(client, executable, fee, metadata)?;
    client.submit_transaction_and_wait(&tx)?;
    Ok(())
}

impl Run for Keepalive {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        ensure!(
            !context.input_instructions() && !context.output_instructions(),
            "keepalive requires direct signed transaction submission"
        );
        let client = Client::from_client(context.client_from_config()?)?;
        let fee = context.transaction_fee_payment()?;
        let metadata = context.transaction_metadata().cloned().unwrap_or_default();
        let height = self.advance(
            || Ok(client.status().get()?.blocks),
            || pulse(&client, fee.clone(), metadata.clone()),
            thread::sleep,
        )?;
        context.println_data(format!("Committed height {height}"))
    }
}

impl Keepalive {
    fn advance(
        &self,
        mut committed_height: impl FnMut() -> Result<u64>,
        mut submit: impl FnMut() -> Result<()>,
        mut sleep: impl FnMut(Duration),
    ) -> Result<u64> {
        let mut height = committed_height()?;
        while height < self.until_height.get() {
            sleep(Duration::from_secs(self.interval_secs.get()));
            let observed = committed_height()?;
            if observed == height {
                submit()?;
                height = committed_height()?;
            } else {
                height = observed;
            }
        }
        Ok(height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Args as Cli;
    use clap::Parser as _;

    #[test]
    fn only_idle_intervals_below_target_get_a_transaction() {
        let args = Keepalive {
            until_height: NonZeroU64::new(12).unwrap(),
            interval_secs: NonZeroU64::new(3).unwrap(),
        };
        for (observations, intervals, pulses) in [(vec![9, 10, 10, 11, 13], 3, 1), (vec![12], 0, 0)]
        {
            let mut observations = observations.into_iter();
            let (mut slept, mut submitted) = (0, 0);
            let final_height = args
                .advance(
                    || Ok(observations.next().unwrap()),
                    || {
                        submitted += 1;
                        Ok(())
                    },
                    |duration| {
                        assert_eq!(duration, Duration::from_secs(3));
                        slept += 1;
                    },
                )
                .unwrap();
            assert!(final_height >= 12);
            assert_eq!((slept, submitted), (intervals, pulses));
        }
    }

    #[test]
    fn keepalive_requires_a_target_and_positive_interval() {
        let args = ["iroha", "app", "gov", "anonymous-parliament", "keepalive"];
        assert!(Cli::try_parse_from(args).is_err());
        assert!(Cli::try_parse_from(args.into_iter().chain(["--until-height", "50"])).is_ok());
        assert!(
            Cli::try_parse_from(args.into_iter().chain([
                "--until-height",
                "50",
                "--interval-secs",
                "0"
            ]))
            .is_err()
        );
    }

    #[test]
    fn finding_document_is_required() {
        let args = [
            "iroha",
            "app",
            "gov",
            "anonymous-parliament",
            "finding-root",
        ];
        assert!(Cli::try_parse_from(args).is_err());
        assert!(Cli::try_parse_from(args.into_iter().chain(["--file", "finding.md"])).is_ok());
    }
}
