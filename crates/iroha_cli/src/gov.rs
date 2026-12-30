//! Governance helpers (app API convenience). Build/submit governance transactions.
mod anonymous_ballot;
mod anonymous_parliament;
pub(crate) use anonymous_parliament::{read_attempt, sortition_intent};
mod audit;
mod deploy;
mod economics;
pub mod parliament;
mod shared;
mod sorafs_authority;
mod vote;
use crate::{Run, RunContext};
pub use audit::AuditDeployArgs;
pub use deploy::{
    DeployMetaArgs, ProposeDeployArgs, ProtectedClearArgs, ProtectedGetArgs, ProtectedSetArgs,
};
use eyre::Result;
pub use parliament::ParliamentCommand;
pub use shared::parse_governance_selector_v1;
pub use vote::{
    LocksGetArgs, ProposalGetArgs, ReferendumGetArgs, TallyGetArgs, UnlockStatsArgs, VoteArgs,
};
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Deployment helpers (propose/meta/audit). Propose deployment of IVM bytecode.
    #[command(subcommand)]
    Deploy(DeployCommand),
    /// Cast a plain ballot on an existing standalone referendum
    Vote(VoteArgs),
    /// Proposal helpers
    #[command(subcommand)]
    Proposal(ProposalCommand),
    /// Lock helpers
    #[command(subcommand)]
    Locks(LocksCommand),
    /// Unlock helpers (expired lock stats)
    #[command(subcommand)]
    Unlock(UnlockCommand),
    /// Referendum helpers
    #[command(subcommand)]
    Referendum(ReferendumCommand),
    /// Tally helpers
    #[command(subcommand)]
    Tally(TallyCommand),
    /// Protected namespace helpers
    #[command(subcommand)]
    Protected(ProtectedCommand),
    /// Observe a SORA Parliament economic facility or public receipt.
    #[command(subcommand)]
    Economics(economics::Command),
    /// Attempt-based private SORA Parliament helpers.
    #[command(subcommand)]
    Parliament(ParliamentCommand),
    /// Anonymous Parliament ballots: credential-free submission and public board/attempt reads.
    #[command(subcommand)]
    AnonymousBallot(anonymous_ballot::AnonymousBallotCommand),
    /// Drive an anonymous SORA Parliament runtime-upgrade attempt.
    #[command(subcommand)]
    AnonymousParliament(anonymous_parliament::Command),
    /// Exact Parliament-voted SoraFS operating-authority drafts and reads.
    #[command(subcommand)]
    SorafsAuthority(sorafs_authority::Command),
}
impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Command::Deploy(cmd) => cmd.run(context),
            Command::Vote(args) => args.run(context),
            Command::Proposal(cmd) => cmd.run(context),
            Command::Locks(cmd) => cmd.run(context),
            Command::Unlock(cmd) => cmd.run(context),
            Command::Referendum(cmd) => cmd.run(context),
            Command::Tally(cmd) => cmd.run(context),
            Command::Protected(cmd) => cmd.run(context),
            Command::Economics(cmd) => cmd.run(context),
            Command::Parliament(cmd) => cmd.run(context),
            Command::AnonymousBallot(cmd) => cmd.run(context),
            Command::AnonymousParliament(cmd) => cmd.run(context),
            Command::SorafsAuthority(cmd) => cmd.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum DeployCommand {
    /// Submit a transaction that proposes deploying IVM bytecode by code and ABI hash
    Propose(ProposeDeployArgs),
    /// Build deploy metadata JSON for protected namespace admission
    Meta(DeployMetaArgs),
    /// Audit stored manifests against governance proposals and code storage
    Audit(AuditDeployArgs),
}
impl Run for DeployCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            DeployCommand::Propose(args) => args.run(context),
            DeployCommand::Meta(args) => args.run(context),
            DeployCommand::Audit(args) => args.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum ProposalCommand {
    /// Get a governance proposal by id (hex)
    Get(ProposalGetArgs),
}
impl Run for ProposalCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            ProposalCommand::Get(args) => args.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum LocksCommand {
    /// Get locks for a referendum id
    Get(LocksGetArgs),
}
impl Run for LocksCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            LocksCommand::Get(args) => args.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum ReferendumCommand {
    /// Get a referendum by id
    Get(ReferendumGetArgs),
}
impl Run for ReferendumCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            ReferendumCommand::Get(args) => args.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum TallyCommand {
    /// Get a tally snapshot by referendum id
    Get(TallyGetArgs),
}
impl Run for TallyCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            TallyCommand::Get(args) => args.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum UnlockCommand {
    /// Show governance unlock sweep stats (expired locks at current height)
    Stats(UnlockStatsArgs),
}
impl Run for UnlockCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            UnlockCommand::Stats(args) => args.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
pub enum ProtectedCommand {
    /// Submit a transaction that replaces the complete list of protected namespaces
    ///
    /// The list is the custom parameter `gov_protected_namespaces`. An entry protects a contract
    /// address if it is `*` (every address), the exact contract address, `dataspace:<id>` with the
    /// decimal ID of the address's data space, or the alias of that data space, such as
    /// `universal`. Any other entry is stored but protects nothing.
    ///
    /// Before you protect an address, check which contracts already run there. Contract-call
    /// transactions to a protected address are refused, unless an enacted deployment proposal names
    /// the contract's current code. So a contract deployed before the list changed can no longer be
    /// called directly. Neither can a contract that Parliament deployed, once its owner activates a
    /// new revision. No proposal can restore the calls, because a deployment proposal needs an
    /// address that was never used. Changing the list restores them.
    ///
    /// Only Parliament can deploy to a protected address. In this release no supported Parliament
    /// ballot can approve a contract deployment, so expect that nobody can deploy there until the
    /// list changes.
    Set(ProtectedSetArgs),
    /// Submit a transaction that empties the list, so that no namespace is protected
    Clear(ProtectedClearArgs),
    /// Get protected namespaces (custom parameter `gov_protected_namespaces`)
    Get(ProtectedGetArgs),
}
impl Run for ProtectedCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            ProtectedCommand::Set(args) => args.run(context),
            ProtectedCommand::Clear(args) => args.run(context),
            ProtectedCommand::Get(args) => args.run(context),
        }
    }
}

#[cfg(test)]
mod cutover_tests {
    use super::Command;
    use clap::Parser as _;

    #[derive(clap::Parser, Debug)]
    struct GovernanceCommandFixture {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn proposal_backed_finalize_and_enact_commands_are_retired() {
        for command in ["finalize", "enact"] {
            let error = GovernanceCommandFixture::try_parse_from(["gov", command])
                .expect_err("legacy governance command must not parse");
            assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
        }
    }

    #[test]
    fn protected_namespaces_are_changed_only_by_the_submitting_command() {
        let parse = |command| {
            GovernanceCommandFixture::try_parse_from([
                "gov",
                "protected",
                command,
                "--namespaces",
                "apps",
            ])
        };
        parse("set").expect("`protected set` must remain registered");
        GovernanceCommandFixture::try_parse_from(["gov", "protected", "clear"])
            .expect("`protected clear` must remain registered");
        let error = parse("apply").expect_err("`protected apply` must not parse");
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }

    #[test]
    fn protected_set_help_warns_about_contracts_that_already_run() {
        let help = GovernanceCommandFixture::try_parse_from(["gov", "protected", "set", "--help"])
            .expect_err("help is reported instead of a command")
            .to_string();
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        for warning in [
            "Contract-call transactions to a protected address are refused",
            "No proposal can restore the calls",
            "no supported Parliament ballot can approve a contract deployment",
            "nobody can deploy there until the list changes",
        ] {
            assert!(help.contains(warning), "missing `{warning}` in: {help}");
        }
    }

    #[test]
    fn standalone_referendum_vote_command_remains_reachable() {
        let ballot = [
            "gov",
            "vote",
            "--referendum-id",
            "standalone-ref",
            "--owner",
            "account",
            "--amount",
            "1",
            "--duration-blocks",
            "10",
            "--direction",
            "Aye",
        ];
        GovernanceCommandFixture::try_parse_from(ballot)
            .expect("standalone referendum vote command must remain registered");
        let error =
            GovernanceCommandFixture::try_parse_from(ballot.into_iter().chain(["--mode", "zk"]))
                .expect_err("the retired voting mode must not parse");
        assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
    }
}
