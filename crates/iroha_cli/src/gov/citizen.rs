//! Citizenship of the configured account: bond the citizenship amount so that the account
//! enters Parliament sortition snapshots (`RegisterCitizen`).

use eyre::{Result, WrapErr as _};
use iroha::data_model::isi::governance::RegisterCitizen;
use iroha_primitives::numeric::Quantity;

use crate::{Run, RunContext};

fn parse_amount(value: &str) -> Result<Quantity, String> {
    value
        .parse::<Quantity>()
        .map_err(|_| "must be a valid non-negative quantity".to_owned())
}

/// Citizenship commands.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Bond `amount` of the citizenship asset from the configured account into the
    /// citizenship escrow; at least the chain's citizenship bond, and never less than an
    /// existing bond.
    Register(RegisterArgs),
}

/// Arguments of `iroha app gov citizen register`.
#[derive(clap::Args, Debug)]
pub struct RegisterArgs {
    /// Amount to bond.
    #[arg(long, value_parser = parse_amount)]
    pub amount: Quantity,
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Register(args) => {
                let owner = context.config().account.clone();
                context
                    .finish([RegisterCitizen {
                        owner,
                        amount: args.amount,
                    }])
                    .wrap_err("citizenship bond")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_parse_as_quantities() {
        assert!(parse_amount("1000000").is_ok());
        assert!(parse_amount("-1").is_err());
        assert!(parse_amount("one").is_err());
    }
}
