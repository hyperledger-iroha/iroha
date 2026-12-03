//! Direct runtime creator and committed attempt identity lookup.

use super::super::driver::read_attempt;
use crate::gov::shared::print_with_summary;
use crate::{BlockingClient, Run, RunContext, quote_and_sign_transaction};
use eyre::{Result, WrapErr, ensure, eyre};
use iroha::client::Client;
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousRuntimeUpgradeRequestV1, CreateAnonymousRuntimeUpgradeAttemptV1,
            checked_anonymous_governance_attempt_id_v1,
        },
        types::{GovernanceAttemptId, ProposalContentId, ProposalKind, RuntimeUpgradeProposal},
    },
    isi::InstructionBox,
    parameter::runtime_upgrade_policy::RuntimeUpgradePolicyV1,
    runtime::lifecycle::{
        ChangeSetV1, RootScopeV1, RuntimeNoticeV1, RuntimeUpgradeActionV1, SelectionTransitionV1,
    },
    transaction::{Executable, TransactionEntrypoint},
};
use std::path::{Path, PathBuf};

/// Anonymous runtime proposal commands.
#[derive(clap::Subcommand, Debug)]
pub enum RuntimeUpgradeCommand {
    /// Submit an initial scheduling request and print its committed attempt ID.
    Create(CreateArgs),
}

/// Submit a direct signed transaction containing one universal runtime creator.
#[derive(clap::Args, Debug)]
pub struct CreateArgs {
    /// Change set as JSON (.json) or a canonical Norito frame.
    #[arg(long)]
    change_set: PathBuf,
    /// Recover the ID for this already submitted entrypoint hash without signing again.
    #[arg(long)]
    committed_transaction: Option<HashOf<TransactionEntrypoint>>,
    /// Exact frozen RuntimeNoticeV1 JSON when recovering after the notice policy changed.
    #[arg(long, requires = "committed_transaction", value_parser = parse_notice)]
    admitted_notice: Option<RuntimeNoticeV1>,
}

fn parse_notice(input: &str) -> Result<RuntimeNoticeV1, String> {
    norito::json::from_str(input).map_err(|error| format!("invalid runtime notice JSON: {error}"))
}

fn read_change_set(path: &Path) -> Result<ChangeSetV1> {
    let bytes = std::fs::read(path).wrap_err_with(|| format!("reading {}", path.display()))?;
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        norito::json::from_slice(&bytes).wrap_err("decoding change-set JSON")
    } else {
        norito::decode_canonical(&bytes).wrap_err("decoding canonical change-set frame")
    }
}

fn creator(change: &ChangeSetV1) -> Result<InstructionBox> {
    ensure!(
        change.root == RootScopeV1::Universal,
        "Parliament governs the universal root"
    );
    let request = CreateAnonymousRuntimeUpgradeAttemptV1 {
        request: AnonymousRuntimeUpgradeRequestV1::Initial {
            action: RuntimeUpgradeActionV1::Schedule(change.clone()),
            provenance: Vec::new(),
        },
    };
    ensure!(
        norito::canonical_frame_len(&request)? <= 1 << 20,
        "canonical runtime creator exceeds 1 MiB"
    );
    Ok(request.into())
}

fn notice(client: &Client, change: &ChangeSetV1) -> Result<RuntimeNoticeV1> {
    let parameters = client.get_parameters()?;
    let parameter = parameters
        .custom
        .get(RuntimeUpgradePolicyV1::parameter_id())
        .ok_or_else(|| eyre!("runtime_upgrade_policy_v1 is not committed"))?;
    let policy = RuntimeUpgradePolicyV1::from_custom_parameter(parameter)?;
    Ok(select_notice(&policy, change))
}

fn select_notice(policy: &RuntimeUpgradePolicyV1, change: &ChangeSetV1) -> RuntimeNoticeV1 {
    // Core selects the longer notice for a restriction or a removal.
    let disabling = change.transitions.iter().any(|t| {
        matches!(
            t,
            SelectionTransitionV1::Restrict { .. }
                | SelectionTransitionV1::Deactivate(_)
                | SelectionTransitionV1::Unbind(_)
                | SelectionTransitionV1::RetireStorage(_)
        )
    });
    if disabling {
        policy.disable
    } else {
        policy.activation
    }
}

fn admitted_proposal(
    change: &ChangeSetV1,
    proposer: &AccountId,
    notice: RuntimeNoticeV1,
    proposed_ms: u64,
) -> Result<(ProposalKind, GovernanceAttemptId)> {
    let proposal = ProposalKind::RuntimeUpgrade(RuntimeUpgradeProposal {
        action: RuntimeUpgradeActionV1::Schedule(change.clone()),
        proposal_operator: proposer.clone(),
        notice,
        proposed_ms,
    });
    let content = ProposalContentId::derive_checked_v1(&proposal)?;
    let id = checked_anonymous_governance_attempt_id_v1(content, 0)?;
    Ok((proposal, id))
}

fn confirm_attempt(
    client: &Client,
    change: &ChangeSetV1,
    instruction: &InstructionBox,
    hash: HashOf<TransactionEntrypoint>,
    before: RuntimeNoticeV1,
) -> Result<GovernanceAttemptId> {
    // proposed_ms is the containing block's timestamp, which is decided after signing.
    let proof = client.get_explorer_transaction_proof(hash)?;
    ensure!(
        proof.transaction.result().is_ok(),
        "the creator transaction was rejected"
    );
    let TransactionEntrypoint::External(tx) = &proof.transaction.entrypoint else {
        return Err(eyre!(
            "the selected transaction is not a direct signed creator"
        ));
    };
    ensure!(
        matches!(tx.instructions(), Executable::Instructions(items) if items.as_ref() == std::slice::from_ref(instruction)),
        "committed transaction differs from the sole requested creator"
    );
    let proposed_ms = u64::try_from(proof.block_header.creation_time().as_millis())?;
    let lookup = |frozen| -> Result<GovernanceAttemptId> {
        let (proposal, id) = admitted_proposal(change, tx.authority(), frozen, proposed_ms)?;
        let record = read_attempt(client, &id)?;
        ensure!(
            record.proposal() == &proposal && record.attempt().id == id,
            "committed attempt identity differs from the creator"
        );
        Ok(id)
    };
    match lookup(before) {
        Ok(id) => Ok(id),
        Err(first) => {
            // A parameter update may have committed while the creator was in flight.
            let after = notice(client, change)?;
            if after == before {
                return Err(first);
            }
            lookup(after)
        }
    }
}

impl Run for RuntimeUpgradeCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let Self::Create(args) = self;
        ensure!(
            !context.input_instructions() && !context.output_instructions(),
            "runtime-upgrade create requires a direct, sole-instruction submission"
        );
        let change = read_change_set(&args.change_set)?;
        let instruction = creator(&change)?;
        let client = context.client_from_config()?;
        ensure!(
            client.network_id() == &change.network,
            "change-set network differs from client configuration"
        );
        let before = match args.admitted_notice {
            Some(frozen) => frozen,
            None => notice(&client, &change)?,
        };
        let hash = match args.committed_transaction {
            Some(hash) => hash,
            None => {
                let blocking = BlockingClient::from_client(client.clone())?;
                let (tx, _) = quote_and_sign_transaction(
                    &blocking,
                    vec![instruction.clone()].into(),
                    context.transaction_fee_payment()?,
                    context.transaction_metadata().cloned().unwrap_or_default(),
                )?;
                let hash = tx.hash_as_entrypoint();
                blocking.submit_transaction_and_wait(&tx).wrap_err_with(|| format!(
                    "creator entrypoint {hash}: if committed, recover with --committed-transaction {hash}"))?;
                hash
            }
        };
        let id = confirm_attempt(&client, &change, &instruction, hash, before).wrap_err_with(|| {
            format!("reading the committed attempt for {hash}. Recover with --committed-transaction {hash}")
        })?;
        print_with_summary(
            context,
            Some(id.to_hex()),
            &norito::json!({
                "governance_attempt_id": (id.to_hex()), "entrypoint_hash": (hash.to_string())
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, KeyPair};
    use iroha_data_model::{
        NetworkId,
        runtime::definition::{DefinitionId, SelectionId},
    };
    use tempfile::tempdir;

    fn change() -> ChangeSetV1 {
        ChangeSetV1 {
            network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
                [0x11; 32],
            ))),
            root: RootScopeV1::Universal,
            predecessor: SelectionId([2; 32]),
            successor: SelectionId([3; 32]),
            effective_height: 1200,
            publish: vec![],
            transitions: vec![],
            qualification: [4; 32],
        }
    }

    #[test]
    fn creator_reads_both_file_encodings_and_caps_the_instruction_frame() {
        let dir = tempdir().unwrap();
        let mut change = change();
        let instruction = creator(&change).unwrap();
        for (ext, bytes) in [
            ("json", norito::json::to_vec(&change).unwrap()),
            ("norito", norito::encode_canonical(&change).unwrap()),
        ] {
            let path = dir.path().join(format!("change.{ext}"));
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(
                creator(&read_change_set(&path).unwrap()).unwrap(),
                instruction
            );
        }
        change.transitions = vec![SelectionTransitionV1::Deactivate(DefinitionId([0; 32])); 32769];
        assert!(creator(&change).unwrap_err().to_string().contains("1 MiB"));
    }

    #[test]
    fn initial_id_depends_on_the_admitted_block_time_and_frozen_notice() {
        let change = change();
        let proposer = AccountId::new(KeyPair::random().public_key().clone());
        let policy = RuntimeUpgradePolicyV1::default();
        assert_eq!(select_notice(&policy, &change), policy.activation);
        let mut disabling = change.clone();
        disabling
            .transitions
            .push(SelectionTransitionV1::Deactivate(DefinitionId([4; 32])));
        assert_eq!(select_notice(&policy, &disabling), policy.disable);
        assert_eq!(
            parse_notice(&norito::json::to_string(&policy.disable).unwrap()).unwrap(),
            policy.disable
        );
        assert!(parse_notice("{}").is_err());
        let (proposal, id) = admitted_proposal(&change, &proposer, policy.activation, 100).unwrap();
        assert_eq!(
            id,
            iroha_data_model::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1 {
                proposal,
                attempt_sequence: 0
            }
            .governance_attempt_id()
        );
        assert_ne!(
            id,
            admitted_proposal(&change, &proposer, policy.activation, 101)
                .unwrap()
                .1
        );
        assert_ne!(
            id,
            admitted_proposal(&change, &proposer, policy.disable, 100)
                .unwrap()
                .1
        );
    }
}
