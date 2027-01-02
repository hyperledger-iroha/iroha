//! Verify native handoffs for wallet maintenance and prepare unsigned recovery instructions.
//! Bind every file and Torii response to the independently selected original native cut.

use super::*;
use eyre::ensure;
use iroha::data_model::{
    isi::sccp::{FundSccpReconciliationV1, ProveSccpRotationV1},
    sccp::{
        deployment::SccpCommitteePinV1, generation::SccpAnchorV1, inbound::SccpSourceProofBytesV1,
        reconciliation::SccpReconciliationStateV1, registry::SccpRouteRevisionV1,
    },
};
use iroha_sccp::{
    api::{SccpForgeryHoldRevisionV1, SccpRotationV1},
    light_client::{
        bsc::BscProofAnchorV1,
        ethereum::{EthereumEventSelectorV1, EthereumProofAnchorV1},
    },
    v1::{
        amount::taira_units,
        finality::{
            QcFixedV1, SccpFinalityHeaderV1, outer_result, rotation_advances, rotation_cause,
            verify_certificate,
        },
    },
};

const MAX_HANDOFF_JSON: usize = 64 * 1024;
/// Kind byte of a rotation that a Solana bridge recorded.
const SOLANA_ROTATION_EVENT: u8 = 4;

#[derive(Debug, clap::Args)]
struct Route {
    #[command(flatten)]
    origin: origin::CurrentOriginArgs,
    /// Destination network (ethereum-mainnet, bsc-mainnet, ton-mainnet, ton-testnet,
    /// ton-testnet-kusd, solana-testnet or ethereum-sepolia).
    #[arg(long, value_parser = parse_network)]
    network: SccpNetworkV1,
    /// Exact registered destination revision.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    revision: u32,
}

/// An external installation proof and original native rotation.
#[derive(Debug, clap::Args)]
pub struct ProveRotationArgs {
    #[command(flatten)]
    route: Route,
    /// Canonical binary Norito SccpSourceProofV1 frame. Select Rotation on EVM or
    /// the rotated external message on TON immediately after the installing checkpoint. On
    /// Solana, prove the witness of the rotation event.
    #[arg(long)]
    proof: PathBuf,
    /// Norito JSON SccpRotationV1 with the native certificate and successor keys.
    #[arg(long)]
    handoff: PathBuf,
}

/// One explicit voluntary contribution to an open reconciliation.
#[derive(Debug, clap::Args)]
pub struct FundArgs {
    #[command(flatten)]
    route: Route,
    /// Exact positive decimal XOR contribution (at most nine significant fractional digits).
    #[arg(long, value_name = "XOR")]
    amount: Numeric,
}

impl Route {
    fn read(
        &self,
        client: &BlockingClient,
        original: &origin::AuthenticatedOrigin,
    ) -> Result<(SccpRouteRevisionV1, SccpForgeryHoldRevisionV1)> {
        let routes = client.sccp().registry()?;
        let route = routes
            .iter()
            .find(|row| row.network == self.network)
            .ok_or_else(|| eyre!("registered destination is absent"))?;
        original.verify_route(self.network, route)?;
        let revision = route
            .revisions
            .get(&self.revision)
            .filter(|r| r.revision == self.revision)
            .ok_or_else(|| eyre!("registered revision is absent"))?;
        let row = hold_row(client, self.network, self.revision)?;
        Ok((*revision, row))
    }
}

// Never call RunContext::finish, including when global transaction flags are supplied.
fn print_unsigned<I: norito::json::JsonSerialize + Into<InstructionBox>>(
    context: &mut impl RunContext,
    instruction: I,
) -> Result<()> {
    ensure!(
        !context.input_instructions(),
        "unsigned recovery refuses --stdin-instructions"
    );
    if context.output_instructions() {
        let instructions: Vec<InstructionBox> = vec![instruction.into()];
        crate::dump_json_stdout(&instructions)
    } else {
        context.print_data(&instruction)
    }
}

fn funding_quote(
    network: SccpNetworkV1,
    revision: &SccpRouteRevisionV1,
    window: &SccpReconciliationStateV1,
    pending_refunds: u128,
    pending_inbound: u128,
    amount: Numeric,
) -> Result<FundSccpReconciliationV1> {
    let quarantine = revision
        .quarantine
        .ok_or_else(|| eyre!("revision is not quarantined"))?;
    ensure!(
        revision.activation.settles() && window.rho.is_none(),
        "funding requires an unpaused quarantine with an open reconciliation"
    );
    let units = taira_units(&amount)?;
    let face = pending_refunds.saturating_add(pending_inbound);
    ensure!(
        revision
            .liability
            .checked_add(units)
            .is_some_and(|after| after <= face
                && after <= revision.max_wrapped_supply
                && after.checked_add(window.forged_supply).is_some()),
        "contribution exceeds uncovered claims or revision limits"
    );
    Ok(FundSccpReconciliationV1 {
        network,
        revision: revision.revision,
        amount,
        quarantine_certificate_id: quarantine.certificate_id,
        opened_at_ms: window.opened_at_ms,
        expected_liability: revision.liability,
    })
}

impl Run for FundArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        taira_units(&self.amount)?;
        self.route
            .origin
            .with_cut(context, |context, cut| self.prepare(context, cut))
    }
}

impl FundArgs {
    fn prepare<C: RunContext>(&self, context: &mut C, cut: &origin::OriginArgs) -> Result<()> {
        let client = blocking(context)?;
        let original = origin::authenticate_origin(context, &client, cut)?;
        let (revision, row) = self.route.read(&client, &original)?;
        let risk = original.verify_risk(self.route.network, self.route.revision, row.risk)?;
        let window = row
            .reconciliation
            .ok_or_else(|| eyre!("reconciliation is absent"))?;
        let refunds = original.verify_funding_window(
            self.route.network,
            self.route.revision,
            &window,
            row.pending_refunds,
        )?;
        let instruction = funding_quote(
            self.route.network,
            &revision,
            &window,
            refunds,
            risk.pending_inbound_amount,
            self.amount.clone(),
        )?;
        original.require_current_cut(&client)?;
        print_unsigned(context, instruction)
    }
}

/// Resolve only the explicit stored checkpoint. Inline finality updates and TON
/// masterchain witnesses are replayed using authenticated consensus sets.
fn read_rotation_proof(
    path: &Path,
    network: SccpNetworkV1,
) -> Result<(SccpSourceProofBytesV1, Option<u64>)> {
    let bytes = origin::bounded_read(path, SCCP_SOURCE_PROOF_MAX_BYTES_V1)?;
    let proof = SccpSourceProofV1::from_frame(&bytes)?;
    proof.expect_network(network.source_chain())?;
    let (event, checkpoint) = match &proof {
        SccpSourceProofV1::Ethereum(p) | SccpSourceProofV1::EthereumSepolia(p) => (
            Some(&p.event),
            match &p.anchor {
                EthereumProofAnchorV1::StoredCheckpoint(row) => Some(row.source_height),
                EthereumProofAnchorV1::FinalityUpdate(_) => None,
            },
        ),
        SccpSourceProofV1::Bsc(p) => (
            Some(&p.event),
            match &p.anchor {
                BscProofAnchorV1::StoredCheckpoint(row) => Some(row.source_height),
                BscProofAnchorV1::Finality(_) => None,
            },
        ),
        SccpSourceProofV1::Ton(p) | SccpSourceProofV1::TonTestnet(p) => {
            ensure!(
                p.message_index > 0,
                "TON rotation needs a preceding checkpoint"
            );
            (None, None)
        }
        // The event names its checkpoint, and the block proof brings its own certificate.
        SccpSourceProofV1::SolanaTestnet(p) => {
            ensure!(
                p.event.first() == Some(&SOLANA_ROTATION_EVENT),
                "Solana rotation needs the witness of a rotation event"
            );
            (None, None)
        }
    };
    if let Some(selector) = event {
        ensure!(
            matches!(selector, EthereumEventSelectorV1::Rotation(log) if log.log_index > 0),
            "EVM rotation needs a Rotation selector after its checkpoint"
        );
    }
    let proof =
        SccpSourceProofBytesV1::new(bytes).map_err(|_| eyre!("invalid source proof length"))?;
    Ok((proof, checkpoint))
}

/// The certified result binds the original header, including its signing root.
/// A retained generation for the old signing committee is therefore unnecessary.
fn check_handoff(
    rotation: &SccpRotationV1,
    network: &[u8; 32],
    instance: &[u8; 32],
    anchor: &SccpAnchorV1,
) -> Result<(SccpFinalityHeaderV1, [u8; 32])> {
    rotation.check_shape()?;
    let cert = &rotation.certificate;
    let x = SccpFinalityHeaderV1::parse(&cert.header)?;
    let qc = QcFixedV1::parse(&cert.qc)?;
    ensure!(
        x.is_active()
            && x.network_id() == *network
            && qc.block_hash == anchor.core_hash
            && outer_result(&x, &qc.result_body).0 == anchor.result,
        "handoff does not match the original native decision"
    );
    verify_certificate(
        instance,
        &cert.qc,
        &cert.header,
        &cert.aggregate_signature,
        &cert.committee,
    )?;
    Ok((x, qc.result_body))
}

// Older signing keys remain able to sign an alternative decision. Bind each
// handoff to the independently authenticated Global prefix before the wallet
// verifies destination-specific expiry, keys, latch and checkpoint state.
pub(in crate::sccp) fn rotation_page(
    client: &BlockingClient,
    original: &origin::AuthenticatedOrigin,
    from: u64,
    target: u64,
) -> Result<Vec<SccpRotationV1>> {
    ensure!(
        target > from && sync_target(from, target)? == target,
        "invalid rotation page interval"
    );
    let count = usize::try_from(target - from)?;
    let rows = client.sccp().rotations(from, count)?;
    verify_page(
        &rows,
        from..target,
        &original.network,
        &original.instance,
        |height| {
            ensure!(
                height <= original.height(),
                "rotation is newer than the selected cut"
            );
            let proof = node_reads::certificate(
                client.client(),
                std::num::NonZeroU64::new(height).ok_or_else(|| eyre!("zero rotation height"))?,
                iroha::data_model::block::consensus::SumeragiRootScope::Global,
            )?;
            let block = original.verify_retained_block(&proof)?;
            ensure!(block.height() == height, "wrong original rotation height");
            Ok(SccpAnchorV1 {
                core_hash: block.core_hash().0,
                result: block.result().0,
            })
        },
    )?;
    Ok(rows)
}

fn verify_page(
    rows: &[SccpRotationV1],
    generations: std::ops::Range<u64>,
    network: &[u8; 32],
    instance: &[u8; 32],
    mut original: impl FnMut(u64) -> Result<SccpAnchorV1>,
) -> Result<()> {
    ensure!(
        !generations.is_empty()
            && rows.len() == usize::try_from(generations.end - generations.start)?,
        "incomplete or oversized original rotation page"
    );
    let mut previous = 0;
    for (row, generation) in rows.iter().zip(generations) {
        let height = row.certificate.height;
        ensure!(height > previous, "non-increasing rotation heights");
        let (header, _) = check_handoff(row, network, instance, &original(height)?)?;
        ensure!(
            header.generation() == generation,
            "rotation page skips or repeats a generation"
        );
        previous = height;
    }
    Ok(())
}

// A staged deployment can rotate before activation, including during a forgery hold.
fn check_progress(
    revision: &SccpRouteRevisionV1,
    proven: Option<SccpCommitteePinV1>,
    x: &SccpFinalityHeaderV1,
) -> Result<SccpCommitteePinV1> {
    let previous = proven.unwrap_or(revision.initial_committee);
    ensure!(
        !revision.destination_frozen
            && revision.activation != SccpRouteActivationV1::Retired
            && rotation_advances(x, &previous, revision.forgery_floor),
        "handoff does not advance a registered, unfrozen deployment"
    );
    Ok(previous)
}

impl Run for ProveRotationArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        self.route
            .origin
            .with_cut(context, |context, cut| self.prepare(context, cut))
    }
}

impl ProveRotationArgs {
    fn prepare<C: RunContext>(&self, context: &mut C, cut: &origin::OriginArgs) -> Result<()> {
        let network = self.route.network;
        let (proof, checkpoint) = read_rotation_proof(&self.proof, network)?;
        let rotation: SccpRotationV1 =
            norito::json::from_slice(&origin::bounded_read(&self.handoff, MAX_HANDOFF_JSON)?)
                .wrap_err("decode original SccpRotationV1 handoff")?;
        let client = blocking(context)?;
        let (original, anchor) = origin::authenticate_origin_with_anchor(
            context,
            &client,
            cut,
            Some(rotation.certificate.height),
        )?;
        let anchor = anchor.ok_or_else(|| eyre!("handoff height outside the original cut"))?;
        let (x, result_body) =
            check_handoff(&rotation, &original.network, &original.instance, &anchor)?;
        let (revision, row) = self.route.read(&client, &original)?;
        let profiles = original.light_client_profiles(&client)?;
        let view = ToriiLightClient::authenticated(&client, &original, network, &profiles)?;
        let progress = original.verified_progress(
            network,
            self.route.revision,
            row.risk,
            &view.light_client,
            &client.sccp().governance_revisions()?,
        )?;
        let previous = check_progress(&revision, progress.rotation, &x)?;
        let next = x
            .generation()
            .checked_add(1)
            .ok_or_else(|| eyre!("successor overflows"))?;
        let successor = original.verify_generation(next, client.sccp().committee(next)?)?;
        ensure!(
            successor.keys == rotation.next_committee
                && successor.committee_root == x.next_committee_root()
                && Some(successor.start_height) == x.height().checked_add(1)
                && successor.start_timestamp_ms == x.timestamp_ms()
                && successor.validity_ms == x.validity_ms()
                && successor.cause == rotation_cause(x.committee_root(), x.next_committee_root()),
            "handoff differs from the retained native successor"
        );
        let anchor = original.completed_witness(x.height(), anchor, |height| {
            Ok(client.sccp().anchor_witness(height)?)
        })?;
        if let Some(height) = checkpoint {
            ensure!(
                view.checkpoint_covering(height)?
                    .is_some_and(|row| row.data.source_height == height),
                "the selected source checkpoint is not retained"
            );
        }
        let evidence = SourceEvidenceV1 {
            proof,
            backfills: Vec::new(),
        };
        let verified = view.replay().verify_evidence(
            &evidence,
            original.source_verification_time_ms(wall_clock_ms()),
        )?;
        ensure!(
            verified
                .event
                .rotation_installation(&revision.deployment, &x, &previous)
                .is_some(),
            "destination event does not install the original handoff on this revision"
        );
        original.require_current_cut(&client)?;
        print_unsigned(
            context,
            ProveSccpRotationV1 {
                network,
                revision: self.route.revision,
                proof: evidence.proof,
                header: rotation.certificate.header,
                result_body,
                anchor,
            },
        )
    }
}

#[cfg(test)]
mod tests;
