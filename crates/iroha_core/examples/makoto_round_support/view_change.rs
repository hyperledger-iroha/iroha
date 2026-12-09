//! Stock view-change evidence for the first ordinary height of the four-seat fixture.
use super::Result;
use iroha_core::{
    state::WorldReadOnly,
    sumeragi::{
        crypto::{BlsCrypto, KeyPairSigner},
        test_chain::{CertifiedTestChain, Signers, fixture_keys},
    },
};
use iroha_data_model::block::decode_framed_signed_block;
use iroha_sumeragi::{
    availability::{AvailableBody, verify_availability},
    crypto::{Crypto as _, Signer, Verifier, form_qc, form_tc},
    message::{Proposal, ProposalMessage, TimeoutVote, Vote, VoteKind, WireMessage},
    topology::Topology,
    types::Signature,
};
use std::{fs, path::Path};

/// Author H2 in view one after a real exact-quorum timeout in view zero.
/// The application bytes must already carry H2/view1. The prepared source can
/// have a different author; all returned availability evidence is generated anew.
pub(super) fn first(
    chain: &mut CertifiedTestChain,
    source: &AvailableBody,
    out: &Path,
) -> Result<(AvailableBody, Signers)> {
    let instance = chain.instance();
    let height = 2;
    let decoded = decode_framed_signed_block(source.payload().as_slice())?;
    assert_eq!(chain.height(), 1);
    assert_eq!(
        (
            decoded.header().height().get(),
            decoded.header().view_change_index()
        ),
        (height, 1)
    );
    let (slot, window) = {
        let state = chain.state().world_view();
        (
            state.consensus_schedule().ready(height)?.clone(),
            state.parameters().sumeragi().demotion_window.get(),
        )
    };
    let cfg = slot.height_config()?;
    let crypto = BlsCrypto::new();
    for member in &slot.epoch.committee {
        crypto.admit(member.validator.public_key(), &member.proof_of_possession)?;
    }
    let topo = Topology::compute(
        &crypto,
        &instance,
        &cfg.epoch,
        &cfg.committee,
        height,
        1,
        window,
        &[],
    );
    let verifier = Verifier::new(&crypto, &instance, &cfg.epoch.id, &cfg.committee);
    let keys = fixture_keys();
    let owner = |seat: u32| -> Result<_> {
        let public = slot.epoch.committee[seat as usize].validator.public_key();
        let key = keys
            .iter()
            .find(|key| key.public_key() == public)
            .ok_or("test seat has no fixture owner")?;
        Ok(KeyPairSigner::new(key)?)
    };
    let mut votes = Vec::new();
    for &seat in topo.round(0).set_a() {
        let mut v = TimeoutVote {
            instance,
            epoch: cfg.epoch.id,
            height,
            view: 0,
            high_pqc: None,
            signer: seat,
            sig: Signature([0; 96]),
            // Every timing-out member held work at the anchor of view 0 (§2.1).
            loaded_since: Some(0),
        };
        let signer = owner(seat)?;
        let shares = [
            signer.sign(&v.preimage()).map_err(|e| format!("{e:?}"))?,
            signer
                .sign(&v.load_preimage().ok_or("load attestation")?)
                .map_err(|e| format!("{e:?}"))?,
        ];
        v.sig = Signature(crypto.aggregate(&shares).map_err(|e| format!("{e:?}"))?.0);
        verifier.verify_timeout(&v).map_err(|e| format!("{e:?}"))?;
        votes.push(v);
    }
    let tc = form_tc(
        &crypto,
        cfg.committee.n(),
        &votes.iter().collect::<Vec<_>>(),
    )
    .map_err(|e| format!("{e:?}"))?;
    verifier.verify_tc(&tc).map_err(|e| format!("{e:?}"))?;
    assert!(tc.high_pqc.is_none());
    let leader = topo.leader(1);
    let mut header = source.header().clone();
    header.origin_view = 1;
    header.proposer = leader;
    header.skipped_leaders = topo.skipped_leader_keys(&cfg.committee, 1, Some(&tc));
    let body = chain.author_payload(header, source.payload().as_slice().to_vec());
    let table = verify_availability(
        instance,
        &cfg,
        body.header(),
        body.availability().as_slice(),
        &crypto,
    )
    .map_err(|e| format!("{e:?}"))?;
    let shape = table.shape();
    table
        .verify_payload(
            body.payload().as_slice(),
            &mut vec![0; shape.encoded_bytes()],
            &mut vec![0; shape.workspace_words()],
            &crypto,
        )
        .map_err(|e| format!("{e:?}"))?;
    let mut proposal = Proposal {
        instance,
        height,
        view: 1,
        header: body.header().clone(),
        justify: Some(tc.clone()),
        parent_qc: None,
        sig: Signature([0; 96]),
    };
    let sign = |p: &mut Proposal| -> Result<()> {
        p.sig = owner(leader)?
            .sign(&p.signing_preimage(&crypto))
            .map_err(|e| format!("{e:?}"))?;
        Ok(())
    };
    let envelope = |p: Proposal| -> Result<Vec<u8>> {
        Ok(WireMessage::Proposal(Box::new(ProposalMessage {
            proposal: p,
            availability: body.availability().clone(),
        }))
        .encode()?)
    };
    sign(&mut proposal)?;
    verifier
        .verify_proposal_signature(leader, &proposal)
        .map_err(|e| format!("{e:?}"))?;
    fs::create_dir_all(out)?;
    fs::write(out.join("message.nrt"), envelope(proposal.clone())?)?;
    fs::write(
        out.join("core-header.nrt"),
        norito::encode_canonical(body.header())?,
    )?;
    fs::write(
        out.join("availability.nrt"),
        norito::encode_canonical(body.availability())?,
    )?;
    fs::write(out.join("payload.nrt"), body.payload().as_slice())?;
    fs::write(out.join("timeout.nrt"), norito::encode_canonical(&tc)?)?;
    fs::write(
        out.join("manifest.json"),
        format!(
            r#"{{"height":2,"view":1,"leader":{leader},"skipped":[{}]}}"#,
            topo.leader(0)
        ),
    )?;
    let mut missing = proposal.clone();
    missing.justify = None;
    sign(&mut missing)?;
    verifier
        .verify_proposal_signature(leader, &missing)
        .map_err(|e| format!("{e:?}"))?;
    fs::write(out.join("missing-timeout.nrt"), envelope(missing)?)?;
    let mut changed = tc;
    changed.view = 1;
    assert!(verifier.verify_tc(&changed).is_err());
    let mut wrong = proposal.clone();
    wrong.justify = Some(changed);
    sign(&mut wrong)?;
    fs::write(out.join("wrong-timeout.nrt"), envelope(wrong)?)?;
    // A valid timeout with a carried PrepareQC requires a re-proposal of the
    // locked header. The original view-one candidate is fresh and differs.
    let alternate = chain.author_proposal(chain.proposal(None, vec![]), Default::default());
    let mut prior = alternate.header().clone();
    prior.proposer = topo.leader(0);
    prior.skipped_leaders.clear();
    let prior = chain.author_payload(prior, alternate.payload().as_slice().to_vec());
    let locked_hash = prior.header().hash(&crypto);
    let prior_result = chain.begin_available_proposal(prior)?.result();
    assert_ne!(locked_hash, proposal.block_hash(&crypto));
    let mut prepares = Vec::new();
    for &seat in topo.round(0).set_a() {
        let mut vote = Vote {
            kind: VoteKind::Prepare,
            instance,
            epoch: cfg.epoch.id,
            height,
            view: 0,
            block_hash: locked_hash,
            result: prior_result,
            signer: seat,
            sig: Signature([0; 96]),
        };
        vote.sig = owner(seat)?
            .sign(&vote.preimage())
            .map_err(|e| format!("{e:?}"))?;
        prepares.push(vote);
    }
    let lock = form_qc(
        &crypto,
        cfg.committee.n(),
        &prepares.iter().collect::<Vec<_>>(),
    )
    .map_err(|e| format!("{e:?}"))?;
    verifier.verify_qc(&lock).map_err(|e| format!("{e:?}"))?;
    let mut locked_votes = votes;
    locked_votes[0].high_pqc = Some(lock.clone());
    locked_votes[0].sig = owner(locked_votes[0].signer)?
        .sign(&locked_votes[0].preimage())
        .map_err(|e| format!("{e:?}"))?;
    let locked_tc = form_tc(
        &crypto,
        cfg.committee.n(),
        &locked_votes.iter().collect::<Vec<_>>(),
    )
    .map_err(|e| format!("{e:?}"))?;
    verifier
        .verify_tc(&locked_tc)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(locked_tc.high_pqc.as_ref(), Some(&lock));
    let mut locked = proposal.clone();
    locked.justify = Some(locked_tc);
    sign(&mut locked)?;
    verifier
        .verify_proposal_signature(leader, &locked)
        .map_err(|e| format!("{e:?}"))?;
    fs::write(out.join("locked-timeout.nrt"), envelope(locked)?)?;
    let mut damaged = proposal;
    damaged.sig.0[0] ^= 1;
    assert!(
        verifier
            .verify_proposal_signature(leader, &damaged)
            .is_err()
    );
    fs::write(out.join("bad-signature.nrt"), envelope(damaged)?)?;
    Ok((body, Signers::Selected(topo.round(1).set_a().try_into()?)))
}
