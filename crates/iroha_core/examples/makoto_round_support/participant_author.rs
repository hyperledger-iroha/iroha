//! Fresh permissioned view-zero proposal with native worker execution and signing admission.
use super::*;
use iroha_sumeragi::{
    api::ControlWitnessContext,
    availability::{AvailableBody, PayloadAuthoring},
    message::BlockHeader,
    preimage::payload_hash,
    proposal_admission::BuiltPayload,
    types::{Hash32, HeightConfig},
};

#[allow(clippy::too_many_arguments)]
pub(super) fn build(
    chain: &mut CertifiedTestChain,
    core: &mut Core,
    actions: &mut Vec<Action>,
    now: &mut u64,
    tip: &CommittedTip,
    cfg: &HeightConfig,
    seat: u32,
    signer: &Observed,
    crypto: &BlsCrypto,
    budget: &AllocationBudget,
    bytes: Vec<u8>,
) -> Result<AvailableBody> {
    let height = tip.height + 1;
    let mut request = None;
    for _ in 0..64 {
        request = actions.iter().find_map(|a| match a {
            Action::BuildPayload {
                req,
                height: h,
                view: 0,
                ..
            } if *h == height => Some(*req),
            _ => None,
        });
        if request.is_some() {
            break;
        }
        *now = core.next_wakeup().max(*now + 1);
        actions.extend(core.handle(*now, Event::Tick));
    }
    let req = request.ok_or("no eligible BuildPayload request")?;
    let context = ControlWitnessContext {
        height,
        view: 0,
        epoch: cfg.epoch.id,
        parent_hash: tip.block_hash,
        parent_result: tip.result,
    };
    // This fixture has no attached NPoS beacon producer. A signed permissioned
    // deployment has no pulse. Require the real executor to validate that exact
    // absence and the application before asking Core for a proposal signature.
    if chain.validated_genesis().consensus_metadata().mode
        != iroha_data_model::parameter::system::SumeragiConsensusMode::Permissioned
    {
        return Err("rotation requires a permissioned genesis".into());
    }
    let witness = iroha_sumeragi::types::ControlWitness::empty();
    let mut payload = PayloadBytes::from_untrusted(bytes).map_err(|_| "payload allocation")?;
    payload
        .admit(budget)
        .map_err(|_| "author admission budget")?;
    let header = BlockHeader {
        instance: chain.instance(),
        epoch: context.epoch,
        height,
        origin_view: 0,
        parent_hash: tip.block_hash,
        parent_result: tip.result,
        payload_hash: payload_hash(crypto, payload.as_slice()),
        availability_digest: Hash32::ZERO,
        payload_len: u32::try_from(payload.as_slice().len())?,
        proposer: seat,
        skipped_leaders: vec![],
        control_witness: witness,
    };
    // The relay supplies the original signed application. Retain exactly one paid
    // source while recovering its real publication authority on the applied parent.
    let body = PayloadAuthoring::new(header.clone(), payload.clone())
        .complete(chain.instance(), cfg, budget, crypto, signer)
        .map_err(|_| "authoring failed")?
        .body;
    let recovered = chain.replay_worker(ExecOp::RecoverProposalAdmission {
        req,
        body: body.clone(),
    });
    let ExecDone::ProposalAdmissionRecovered(Ok(admission)) = recovered else {
        return Err(format!("proposal admission failed: {recovered:?}").into());
    };
    let executed = chain.replay_worker(ExecOp::Execute {
        block: Arc::new(body.clone()),
        block_hash: body.hash(crypto),
        certified: false,
    });
    if !matches!(
        executed,
        ExecDone::Executed(Ok(Some(ExecOutcome::Valid { .. })))
    ) {
        return Err(format!("worker refused author input {executed:?}").into());
    }
    let built = core.handle(
        *now,
        Event::PayloadBuilt {
            req,
            payload: Some(BuiltPayload {
                payload: payload.clone(),
                admission,
            }),
        },
    );
    if !built
        .iter()
        .any(|a| matches!(a,Action::BuildControlWitness{req:r,context:c} if *r==req && *c==context))
    {
        return Err("control request differs from worker source".into());
    }
    actions.extend(built);
    let authorized = core.handle(
        *now,
        Event::ControlWitnessBuilt {
            req,
            context,
            witness,
        },
    );
    if !authorized.iter().any(|a| matches!(a,Action::AuthorPayload{req:r,config,header:h,payload:p} if *r==req && config==cfg && h==&header && p==&payload)){
        return Err("author request differs from paid source".into());
    }
    actions.extend(authorized);
    actions.extend(core.handle(
        *now,
        Event::PayloadAuthored {
            req,
            body: body.clone(),
        },
    ));
    Ok(body)
}
