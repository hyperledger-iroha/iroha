//! The advance of Taira's light client that a claim or a refund sends first when its burn or its
//! void lies in an epoch that the light client does not store yet.
//!
//! The advance is a transaction and a journal step of its own, like a backfill. It carries no
//! expected state, so one that comes second changes nothing. Once the light client of a cut
//! stores what a retained advance brings, its step ends as superseded and the run goes on.

use super::*;
use iroha_data_model::{
    isi::sccp::AdvanceSccpLightClientV1,
    nexus::FeeDebitSource,
    sccp::{escrow::sccp_taira_xor_asset_definition_id, light_client::SccpLcAdvanceBytesV1},
    transaction::{Executable, SignedTransaction},
};
use iroha_sccp::light_client::proof::keeper_advance_network;
use iroha_sccp_rpc::builders::VerifiedBuildError;
use iroha_sccp_wallet::{
    flow::SccpFlowActionV1,
    journal::{SccpJournalOutcomeV1, SccpStepOutcomeKindV1},
};
use iroha_torii_shared::{FeeQuoteDecision, FeeQuoteResponse};

/// Taira gave no confirmation that it took an advance. The relayers start again with a newer cut
/// when they read "export a newer cut".
pub(super) const NOT_TAKEN: &str = "Taira did not confirm that it took the advance of its light \
     client, for example because somebody else was faster; export a newer cut and run the same \
     command again, which goes on from there";

/// The command that an advance serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Purpose {
    /// `iroha sccp claim`, which proves a burn.
    Claim,
    /// `iroha sccp refund`, which proves a void.
    Refund,
}

impl Purpose {
    /// How its texts name the command.
    const fn name(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Refund => "refund",
        }
    }

    /// What it proves.
    pub(super) const fn event(self) -> &'static str {
        match self {
            Self::Claim => "burn",
            Self::Refund => "void",
        }
    }
}

/// How a run comes to the advances that its proof needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CatchUp {
    /// Not at all: the light client has to do as it is.
    Never,
    /// By at most one, in its own transaction before the proof.
    Separate,
    /// By at most this many advances and backfills, in the bundle of the recipient.
    Bundled(u16),
}

impl CatchUp {
    /// What the arguments of a claim on `network` allow. `--no-advance` is no part of it: the
    /// claim still finds out whether an advance is needed, and says so.
    pub(super) fn of(args: &ClaimArgs, network: SccpNetworkV1) -> Self {
        if args.self_claim {
            Self::Bundled(args.max_advances)
        } else {
            Self::alone(network)
        }
    }

    /// What a run on `network` does that is no bundle of the recipient. A refund never is one.
    pub(super) const fn alone(network: SccpNetworkV1) -> Self {
        if keeper_pace(network).is_some() {
            Self::Separate
        } else {
            Self::Never
        }
    }

    /// The most advances that one run builds.
    pub(super) fn limit(self) -> usize {
        match self {
            Self::Never => 0,
            Self::Separate => 1,
            Self::Bundled(limit) => usize::from(limit),
        }
    }
}

/// How long Taira's validators can take to advance the light client by themselves (§4.13.4), for
/// the source chains whose light client a claim or a refund advances.
pub(super) const fn keeper_pace(network: SccpNetworkV1) -> Option<&'static str> {
    match network.source_chain() {
        SccpNetworkV1::TonMainnet | SccpNetworkV1::TonTestnet => Some("up to about one hour"),
        SccpNetworkV1::EthereumMainnet | SccpNetworkV1::EthereumSepolia => Some("up to 3.5 days"),
        _ => None,
    }
}

/// The command that advances the light client of `network`'s source chain by one step.
fn command(network: SccpNetworkV1) -> String {
    format!(
        "iroha sccp light-client advance --network {}",
        network.source_chain().profile_key()
    )
}

/// The advance to send before the proof for `purpose`, if that needs one.
///
/// # Errors
/// With `--no-advance`, names the command that sends it and how long the validators take.
pub(super) fn before(
    purpose: Purpose,
    network: SccpNetworkV1,
    advances: Vec<AdvanceSccpLightClientV1>,
    no_advance: bool,
) -> Result<Option<AdvanceSccpLightClientV1>> {
    let advance = advances.into_iter().next();
    eyre::ensure!(
        advance.is_none() || !no_advance,
        "Taira cannot check the {} yet, because its light client of {} does not know the newest \
         validators there, and --no-advance was given. Nothing was sent. Taira's validators advance \
         the light client by themselves, which takes {}. To do it now, run `{}`. Then run the {} \
         again with a newer cut",
        purpose.event(),
        network.source_chain().profile_key(),
        keeper_pace(network).unwrap_or("an unknown time"),
        command(network),
        purpose.name()
    );
    Ok(advance)
}

/// One advance does not make the event provable. Another one could only be built on a guess.
pub(super) fn not_enough(
    purpose: Purpose,
    network: SccpNetworkV1,
    missing: &VerifiedBuildError,
) -> eyre::Report {
    eyre!(
        "no proof of the {} yet, even after one advance of Taira's light client of {} \
         ({missing}). Nothing was sent. If the light client is further behind, run `{}` until it \
         has caught up. Then run the {} again with a newer cut",
        purpose.event(),
        network.source_chain().profile_key(),
        command(network),
        purpose.name()
    )
}

/// Send the advance that the proof for `purpose` needs first, or go on with the same one of an
/// earlier run. The cut of this run cannot show its effect, so the proof is up to the next run.
pub(super) fn send<C: RunContext>(
    context: &mut C,
    original: &origin::AuthenticatedOrigin,
    flow: &flows::Flow,
    purpose: Purpose,
    advance: AdvanceSccpLightClientV1,
    evidence: Vec<SccpEvidenceItemV1>,
) -> Result<()> {
    let network = advance.network;
    if context.output_instructions() {
        let name = purpose.name();
        eprintln!(
            "This is not the {name} yet, but only the advance of Taira's light client that it \
             needs first. Once Taira has it, run the same command again with a newer cut for the \
             {name}."
        );
    }
    let outcome = flows::taira_announced(
        context,
        original,
        flow,
        SccpFlowActionV1::Advance,
        vec![advance.into()],
        evidence,
        &|quote| notice(purpose, network, quote),
    )?;
    require_newest_cut(purpose, outcome.as_ref())
}

/// Refuse to end well with an advance that an earlier run has finished. That run had a newer cut,
/// because the light client of this one still lacks what the advance brought.
fn require_newest_cut(purpose: Purpose, outcome: Option<&SccpJournalOutcomeV1>) -> Result<()> {
    eyre::ensure!(
        !flows::confirmed(outcome),
        "the {} was not sent: the selected cut is older than the advance of the light client that \
         an earlier run has finished; export a newer cut and run the same command again",
        purpose.name()
    );
    Ok(())
}

/// What a run says before it sends an advance: what it is, who pays and how much.
pub(super) fn notice(purpose: Purpose, network: SccpNetworkV1, quote: &FeeQuoteResponse) -> String {
    let FeeQuoteDecision::Accepted { debit_source, .. } = &quote.decision;
    let payer = match debit_source {
        FeeDebitSource::Account(account) => format!("your account {account}"),
        FeeDebitSource::SponsorProgram(program) => format!("the sponsor program {program}"),
    };
    let xor = sccp_taira_xor_asset_definition_id();
    let most: Vec<String> = quote
        .components
        .iter()
        .map(|component| {
            if component.asset_definition_id == xor {
                format!("{} XOR", component.max_amount)
            } else {
                format!("{} {}", component.max_amount, component.asset_definition_id)
            }
        })
        .collect();
    // The transaction signs what the quote names, and Taira charges a failure only within that.
    let fee = if most.is_empty() {
        "nothing, even if it fails".to_owned()
    } else {
        format!("at most {}", most.join(" and "))
    };
    let (event, name) = (purpose.event(), purpose.name());
    format!(
        "Taira cannot check the {event} yet, because it does not know the newest validators of {}. \
         So this run does not send the {name}. It first sends Taira their signed list (an advance \
         of its light client), as a transaction of its own. That costs {payer} {fee}. The {name} \
         follows when you run the same command again with a newer cut. With --no-advance nothing is \
         sent, and you wait until Taira's validators do this by themselves, which takes {}.",
        network.source_chain().profile_key(),
        keeper_pace(network).unwrap_or("an unknown time")
    )
}

/// Whether `replay` already stores every epoch that `advance` brings.
pub(super) fn brings_nothing(
    replay: &LightClientReplayV1,
    advance: &SccpLcAdvanceBytesV1,
    now: u64,
) -> bool {
    replay
        .clone()
        .advance(advance, now)
        .is_ok_and(|delta| delta.new_sets.is_empty())
}

/// The advance that `transaction` consists of, unless it is a backfill or something else.
fn sole_advance(transaction: &SignedTransaction) -> Option<&AdvanceSccpLightClientV1> {
    let Executable::Instructions(instructions) = &transaction.payload().instructions else {
        return None;
    };
    let instructions: &[InstructionBox] = instructions;
    let [only] = instructions else {
        return None;
    };
    only.as_any()
        .downcast_ref::<AdvanceSccpLightClientV1>()
        .filter(|sent| keeper_advance_network(sent.advance.as_bytes()) == Some(sent.network))
}

/// The end of a retained advance whose epochs the light client of the selected cut stores
/// without it, because somebody else was faster.
pub(super) fn superseded(
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    transaction: &SignedTransaction,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let Some(sent) = sole_advance(transaction) else {
        return Ok(None);
    };
    let profiles = original.light_client_profiles(client)?;
    let stored = ToriiLightClient::authenticated(client, original, sent.network, &profiles)?;
    let now = original.source_verification_time_ms(wall_clock_ms());
    if !brings_nothing(&stored.replay(), &sent.advance, now) {
        return Ok(None);
    }
    Ok(Some(SccpJournalOutcomeV1 {
        outcome: SccpStepOutcomeKindV1::Superseded,
        transaction: transaction.hash().as_ref().to_vec(),
        evidence: vec![
            flows::evidence("taira.original_cut", &original.receipt_cut())?,
            flows::evidence("taira.light_client", &stored.light_client)?,
        ],
    }))
}

#[cfg(test)]
mod tests;
