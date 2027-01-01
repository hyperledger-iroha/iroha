//! The Solana side of the transfer, control and upkeep commands.

use iroha::data_model::{bridge::SccpNetworkV1, sccp::outbound::SccpOutboundMessageRecordV1};
use iroha_sccp_wallet::{flow::SccpFlowActionV1 as Action, pure::solana::transaction::SolanaKeyV1};

use super::{
    super::{
        FinalizeArgs, administration, finalization, parse_proof_height, reconcile,
        require_requested_message, route_deployment,
    },
    *,
};
use crate::RunContext;

const CHAIN: SccpNetworkV1 = SccpNetworkV1::SolanaMainnet;

/// Connect to the Solana route of `revision`, or to the live one.
pub(in crate::sccp) fn destination(
    config: &SccpClientConfig,
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    revision: Option<u32>,
    rpc_url: &str,
) -> Result<SolanaDestination> {
    use iroha::data_model::sccp::deployment::SccpDeploymentV1;
    let (SccpDeploymentV1::Solana(deployment), destination) =
        route_deployment(client, original, CHAIN, revision)?
    else {
        return Err(eyre!("the Solana route has another deployment family"));
    };
    SolanaDestination::connect(config, rpc_url, &deployment, destination)
}

/// The certificate is on the ledger, but the endpoint that answered does not show it yet.
fn certificate_not_shown() -> eyre::Report {
    eyre!("the Solana endpoint does not show the stored certificate yet; rerun this command")
}

/// The address of the wallet whose key is in this file.
pub(in crate::sccp) fn owner(key_file: &std::path::Path) -> Result<String> {
    Ok(address::encode(&SolanaKeyV1::load(key_file)?.public_key()))
}

/// One command that sends Solana transactions, paid and signed with `key`.
pub(in crate::sccp) struct Session<'a> {
    client: &'a BlockingClient,
    original: &'a origin::AuthenticatedOrigin,
    flow: &'a flows::Flow,
    destination: SolanaDestination,
    key: SolanaKeyV1,
    revision: u32,
}

impl<'a> Session<'a> {
    /// Connect to the route of `revision` and load the key that pays.
    pub(in crate::sccp) fn open(
        context: &impl RunContext,
        (client, original): (&'a BlockingClient, &'a origin::AuthenticatedOrigin),
        flow: &'a flows::Flow,
        revision: u32,
        rpc_url: &str,
        key_file: &std::path::Path,
    ) -> Result<Self> {
        Ok(Self {
            client,
            original,
            flow,
            destination: destination(
                &context.sccp_config()?,
                client,
                original,
                Some(revision),
                rpc_url,
            )?,
            key: SolanaKeyV1::load(key_file)?,
            revision,
        })
    }

    fn recover(&self, context: &mut impl RunContext, action: Action) -> Result<bool> {
        flows::recover_solana(context, (self.flow, action), &self.destination, || Ok(()))
    }

    fn step(
        &self,
        context: &mut impl RunContext,
        action: Action,
        call: &Call,
        items: Vec<SccpEvidenceItemV1>,
    ) -> Result<bool> {
        // Storing a certificate is a step of its own, whatever it is stored for.
        let action = if call.stores_certificate() {
            Action::Checkpoint
        } else {
            action
        };
        flows::solana(
            context,
            (self.flow, action),
            &self.destination,
            &self.key,
            call,
            items,
        )
    }

    /// Bring the committee and the newest pause control to the route; true when both are current.
    pub(in crate::sccp) fn ready(
        &self,
        context: &mut impl RunContext,
        minting: bool,
    ) -> Result<bool> {
        let pending = self.flow.pending()?.map(|step| step.record().action);
        if let Some(action @ (Action::Checkpoint | Action::Control)) = pending {
            self.recover(context, action)?;
            if self.flow.pending()?.is_some() {
                return Ok(false);
            }
        }
        for _ in 0..3 {
            match finalization::observe_next(
                self.client,
                self.original,
                (CHAIN, self.revision),
                &self.destination.monitor_observe(None)?,
                minting,
            )? {
                finalization::Next::Finalize => return Ok(true),
                finalization::Next::Checkpoint { from, target } => {
                    let rotations =
                        reconcile::rotation_page(self.client, self.original, from, target)?;
                    let payer = self.key.public_key();
                    for call in
                        self.destination
                            .rotation_calls(payer, &rotations, target, self.original)?
                    {
                        let items = vec![flows::evidence("taira.verified_rotations", &rotations)?];
                        if !self.step(context, Action::Checkpoint, &call, items)? {
                            return Ok(false);
                        }
                    }
                }
                finalization::Next::Control(nonce) => {
                    if !self.control(context, nonce, "latest")? {
                        return Ok(false);
                    }
                }
            }
        }
        context.println(
            "Destination prerequisites advanced; rerun this flow to continue from its retained progress.",
        )?;
        Ok(false)
    }

    /// Apply one pause control: its certificate first, then the control.
    fn control(&self, context: &mut impl RunContext, nonce: u64, at: &str) -> Result<bool> {
        let bundle = self.client.sccp().control_proof(
            CHAIN,
            self.revision,
            nonce,
            parse_proof_height(at)?,
        )?;
        for _ in 0..2 {
            let payer = self.key.public_key();
            let call = self
                .destination
                .control_call(payer, &bundle, self.original)?;
            let items = vec![flows::evidence("taira.verified_control", &bundle)?];
            if !self.step(context, Action::Control, &call, items)? {
                return Ok(false);
            }
            if !call.stores_certificate() {
                return Ok(true);
            }
        }
        Err(certificate_not_shown())
    }

    /// Prove a transfer from Taira: its certificate first, then the mint or the void.
    fn message(
        &self,
        context: &mut impl RunContext,
        (action, purpose): (Action, BundlePurposeV1),
        message_id: &[u8; 32],
        at: &str,
        required_control: u64,
    ) -> Result<bool> {
        let bundle = self
            .client
            .sccp()
            .message_proof(message_id, parse_proof_height(at)?)?;
        require_requested_message(message_id, &bundle.message_id)?;
        for _ in 0..2 {
            let call = self.destination.message_call(
                self.key.public_key(),
                &bundle,
                purpose,
                self.original,
                required_control,
            )?;
            let items = vec![flows::evidence("taira.verified_message_bundle", &bundle)?];
            if !self.step(context, action, &call, items)? {
                return Ok(false);
            }
            if !call.stores_certificate() {
                return Ok(true);
            }
        }
        Err(certificate_not_shown())
    }

    /// `iroha sccp finalize`: mint a transfer from Taira.
    pub(in crate::sccp) fn finalize(
        &self,
        context: &mut impl RunContext,
        record: &SccpOutboundMessageRecordV1,
        message_id: [u8; 32],
        at: &str,
    ) -> Result<()> {
        if self.recover(context, Action::Finalize)? {
            return Ok(());
        }
        // Before any prerequisite of the mint is paid for.
        self.destination
            .require_open(record.nonce, message_id, false)?;
        if !self.ready(context, true)? {
            return Ok(());
        }
        let required =
            administration::latest_control_nonce(self.client, self.original, CHAIN, self.revision)?;
        self.message(
            context,
            (Action::Finalize, BundlePurposeV1::Finalize),
            &message_id,
            at,
            required,
        )
        .map(drop)
    }

    /// `iroha sccp void`: use up the nonce of an expired transfer, or of a frozen route's.
    pub(in crate::sccp) fn void(
        &self,
        context: &mut impl RunContext,
        record: &SccpOutboundMessageRecordV1,
        message_id: [u8; 32],
        at: &str,
        frozen: bool,
    ) -> Result<()> {
        if self.recover(context, Action::Void)? {
            return Ok(());
        }
        self.destination
            .require_open(record.nonce, message_id, true)?;
        if frozen {
            let call = self.destination.void_frozen_call(
                self.key.public_key(),
                record.nonce,
                message_id,
                self.original,
            )?;
            let items = vec![flows::evidence("taira.outbound_to_void", record)?];
            return self.step(context, Action::Void, &call, items).map(drop);
        }
        // A certificate that an interrupted run was storing.
        self.recover(context, Action::Checkpoint)?;
        self.message(
            context,
            (Action::Void, BundlePurposeV1::VoidExpired),
            &message_id,
            at,
            0,
        )
        .map(drop)
    }

    /// `iroha sccp control apply`.
    pub(in crate::sccp) fn apply_control(
        &self,
        context: &mut impl RunContext,
        nonce: u64,
        at: &str,
    ) -> Result<()> {
        if self.recover(context, Action::Control)? {
            return Ok(());
        }
        self.recover(context, Action::Checkpoint)?;
        self.control(context, nonce, at).map(drop)
    }

    /// `iroha sccp burn`: burn the key's tokens for `recipient`. `guard` checks that Taira can
    /// still take the burn, before it is signed and again before an older one is sent.
    pub(in crate::sccp) fn burn(
        &self,
        context: &mut impl RunContext,
        amount: u128,
        recipient: &[u8],
        intent: SccpEvidenceItemV1,
        guard: impl Fn() -> Result<Vec<SccpEvidenceItemV1>>,
    ) -> Result<()> {
        let burning = (self.flow, Action::Burn);
        if flows::recover_solana(context, burning, &self.destination, || guard().map(drop))? {
            return Ok(());
        }
        let mut items = guard()?;
        items.push(intent);
        // The flow names the burn's record, so a second attempt cannot burn twice.
        let nonce = u64::from_be_bytes(self.flow.id().id[..8].try_into()?);
        let call = self.destination.burn_call(
            self.key.public_key(),
            nonce,
            amount,
            recipient,
            self.original,
        )?;
        self.step(context, Action::Burn, &call, items).map(drop)
    }
}

/// The action and the unsigned message of the next step of `iroha sccp finalize --emit`.
pub(in crate::sccp) fn unsigned_finalize(
    (client, original): (&BlockingClient, &origin::AuthenticatedOrigin),
    destination: &SolanaDestination,
    record: &SccpOutboundMessageRecordV1,
    message_id: [u8; 32],
    payer: [u8; 32],
    args: &FinalizeArgs,
) -> Result<(&'static str, Vec<u8>)> {
    destination.require_open(record.nonce, message_id, false)?;
    let route = (CHAIN, record.revision);
    let observed = destination.monitor_observe(None)?;
    let (name, call) = match finalization::observe_next(client, original, route, &observed, true)? {
        finalization::Next::Checkpoint { from, target } => {
            let rotations = reconcile::rotation_page(client, original, from, target)?;
            let calls = destination.rotation_calls(payer, &rotations, target, original)?;
            let call = calls.into_iter().next();
            (
                "checkpoint",
                call.ok_or_else(|| eyre!("rotation plan is empty"))?,
            )
        }
        finalization::Next::Control(nonce) => {
            let at = parse_proof_height("latest")?;
            let bundle = client
                .sccp()
                .control_proof(CHAIN, record.revision, nonce, at)?;
            (
                "control",
                destination.control_call(payer, &bundle, original)?,
            )
        }
        finalization::Next::Finalize => {
            let at = parse_proof_height(&args.at)?;
            let bundle = client.sccp().message_proof(&message_id, at)?;
            require_requested_message(&message_id, &bundle.message_id)?;
            let required =
                administration::latest_control_nonce(client, original, CHAIN, record.revision)?;
            let purpose = BundlePurposeV1::Finalize;
            (
                "finalize",
                destination.message_call(payer, &bundle, purpose, original, required)?,
            )
        }
    };
    let name = if call.stores_certificate() {
        "checkpoint"
    } else {
        name
    };
    Ok((name, destination.unsigned(payer, &call.instruction)?))
}
