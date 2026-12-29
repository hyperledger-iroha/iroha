//! Print the governed records that make Stock races affordable. Sends nothing.
//!
//! Input is the exact body of `GET /v1/parameters` from the selected network, so
//! the tariff keeps that network's fee asset, sink and vault custody accounts.
use std::{
    num::{NonZeroU32, NonZeroU64},
    path::PathBuf,
};

use clap::{Args as ClapArgs, Parser, Subcommand};
use eyre::{Result, WrapErr as _, bail, eyre};
use iroha::{
    account_address::parse_account_address,
    data_model::{
        block::consensus::RootFeePolicy,
        nexus::{
            FeeSponsorProgramId, FeeSponsorProgramRevision, STOCK_RACE_FEE_CAP,
            StockRaceSponsorLimits, check_stock_race_tariff, max_race_fee, max_replay_fee,
            stock_race_sponsor_revision, stock_race_tariff,
        },
        parameter::{Parameter, Parameters},
    },
};
use iroha_primitives::numeric::Quantity;

#[derive(Parser, Debug)]
#[command(
    about = "Print Stock race fee terms for review. Sends nothing",
    version
)]
struct Args {
    /// Body of `GET /v1/parameters` from the network that will use the terms.
    #[arg(long)]
    parameters_json: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Tariff for `iroha ledger parameter set`.
    Tariff,
    /// The present tariff in the same form, to restore it later.
    Rollback,
    /// Sponsor revision for `taira_fee_sponsor_program --revision-json`.
    Revision(Program),
    /// Largest fees under the present tariff and under the lower one.
    Limits,
}

#[derive(ClapArgs, Debug)]
struct Program {
    /// Account that owns and funds the program.
    #[arg(long)]
    sponsor: String,
    #[arg(long, default_value_t = 369)]
    chain_discriminant: u16,
    #[arg(long, default_value = "sora_cars")]
    name: String,
    #[arg(long, default_value_t = 1)]
    revision: u64,
    #[arg(long, default_value = "5")]
    races_per_account_epoch: NonZeroU32,
    #[arg(long, default_value = "200")]
    races_per_epoch: NonZeroU32,
    #[arg(long, default_value = "4")]
    races_per_block: NonZeroU32,
    #[arg(long, default_value = "3600")]
    epoch_length_blocks: NonZeroU64,
    /// Amount that always stays in the vault.
    #[arg(long, default_value = "1")]
    reserve_floor: Quantity,
}

fn current_policy(body: &[u8]) -> Result<RootFeePolicy> {
    let parameters: Parameters =
        norito::json::from_slice(body).wrap_err("parse the network parameters")?;
    let parameter = parameters
        .custom()
        .get(&RootFeePolicy::parameter_id())
        .ok_or_else(|| eyre!("the network has no root_fees_v1 parameter"))?;
    Ok(RootFeePolicy::from_custom_parameter(parameter)?)
}

fn revision(policy: &RootFeePolicy, program: Program) -> Result<FeeSponsorProgramRevision> {
    // A budget in races means nothing at a rate that no wallet would accept.
    check_stock_race_tariff(policy).wrap_err("lower the tariff on this network first")?;
    let sponsor = parse_account_address(&program.sponsor, Some(program.chain_discriminant))
        .wrap_err("parse --sponsor")?
        .to_account_id()
        .map_err(|error| eyre!(error.to_string()))?;
    let id = FeeSponsorProgramId::new(sponsor, program.name.parse().wrap_err("parse --name")?);
    Ok(stock_race_sponsor_revision(
        id,
        program.revision,
        policy,
        &StockRaceSponsorLimits {
            races_per_account_epoch: program.races_per_account_epoch,
            races_per_epoch: program.races_per_epoch,
            races_per_block: program.races_per_block,
            epoch_length_blocks: program.epoch_length_blocks,
            reserve_floor: program.reserve_floor,
        },
    )?)
}

fn render(body: &[u8], command: Command) -> Result<String> {
    let current = current_policy(body)?;
    let parameter = |policy: RootFeePolicy| -> Result<String> {
        let parameter = Parameter::Custom(policy.into_custom_parameter()?);
        Ok(norito::json::to_json_pretty(&parameter)?)
    };
    match command {
        Command::Tariff => {
            let lower = stock_race_tariff(current.clone())?;
            if lower == current {
                bail!("this network already has the Stock race tariff");
            }
            parameter(lower)
        }
        Command::Rollback => parameter(current),
        Command::Revision(program) => {
            Ok(norito::json::to_json_pretty(&revision(&current, program)?)?)
        }
        Command::Limits => {
            let lower = stock_race_tariff(current.clone())?;
            let amounts = |policy: &RootFeePolicy| -> Result<norito::json::Value> {
                Ok(norito::json!({
                    "per_instruction_fee": (policy.per_instruction_fee),
                    "per_gas_unit_fee": (policy.per_gas_unit_fee),
                    "largest_transaction": (max_replay_fee(policy)?),
                    "largest_race_without_dispute": (max_race_fee(policy)?),
                }))
            };
            let (present, lower) = (amounts(&current)?, amounts(&lower)?);
            Ok(norito::json::to_json_pretty(&norito::json!({
                "wallet_limit_per_transaction": STOCK_RACE_FEE_CAP,
                "present": present,
                "lower": lower,
            }))?)
        }
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let body = std::fs::read(&args.parameters_json)
        .wrap_err_with(|| format!("read {}", args.parameters_json.display()))?;
    println!("{}", render(&body, args.command)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::{
        account::AccountId, asset::AssetDefinitionId, block::consensus::RootFeeExemptions,
    };
    use iroha_test_samples::ALICE_ID;

    fn policy() -> RootFeePolicy {
        let account: AccountId = ALICE_ID.clone();
        RootFeePolicy {
            fee_asset_id: AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::parse_fully_qualified("app.acme").unwrap(),
                "xor".parse().unwrap(),
            ),
            fee_sink_account_id: account.clone(),
            sponsor_vault_custody_account_id: account,
            successful_claim_fee_exempt_authorities: RootFeeExemptions::new(),
            base_fee: Quantity::zero(),
            per_byte_fee: Quantity::zero(),
            per_instruction_fee: "0.001".parse().unwrap(),
            per_gas_unit_fee: "0.00005".parse().unwrap(),
        }
    }

    fn body(policy: RootFeePolicy) -> Vec<u8> {
        let mut parameters = Parameters::default();
        parameters.set_parameter(Parameter::Custom(policy.into_custom_parameter().unwrap()));
        norito::json::to_vec(&parameters).unwrap()
    }

    fn printed(policy: RootFeePolicy, command: Command) -> Result<RootFeePolicy> {
        let Parameter::Custom(parameter) =
            norito::json::from_str(&render(&body(policy), command)?)?
        else {
            bail!("custom parameter expected");
        };
        Ok(RootFeePolicy::from_custom_parameter(&parameter)?)
    }

    fn program() -> Program {
        let args = Args::parse_from([
            "taira_stock_race_fees",
            "--parameters-json",
            "unused",
            "revision",
            "--sponsor",
            &iroha::data_model::account::AccountAddress::from_account_id(&ALICE_ID)
                .unwrap()
                .to_i105_for_discriminant(369)
                .unwrap(),
        ]);
        let Command::Revision(program) = args.command else {
            panic!("revision command");
        };
        program
    }

    #[test]
    fn prints_the_tariff_and_its_exact_rollback() {
        let lower = printed(policy(), Command::Tariff).unwrap();
        assert_eq!(lower, stock_race_tariff(policy()).unwrap());
        assert_eq!(printed(policy(), Command::Rollback).unwrap(), policy());
        assert!(render(&body(lower), Command::Tariff).is_err());
        assert!(
            render(&body(policy()), Command::Limits)
                .unwrap()
                .contains("75.001")
        );
    }

    #[test]
    fn prints_a_revision_only_for_a_network_with_an_affordable_tariff() {
        assert!(render(&body(policy()), Command::Revision(program())).is_err());
        let lower = stock_race_tariff(policy()).unwrap();
        let text = render(&body(lower), Command::Revision(program())).unwrap();
        let revision: FeeSponsorProgramRevision = norito::json::from_str(&text).unwrap();
        revision.validate().unwrap();
        assert_eq!(revision.program_id.sponsor, *ALICE_ID);
        assert_eq!(
            revision.asset_budgets[0].per_program_epoch,
            "3.54".parse().unwrap()
        );
    }
}
