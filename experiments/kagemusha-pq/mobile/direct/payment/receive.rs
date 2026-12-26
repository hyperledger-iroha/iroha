//! A signed credit from a batched Bootstrap and a signed batched Send.
//! The recipient does not receive either prover's private opening state.

use super::*;

#[test]
#[ignore = "two reconstructed batched parents, authorized Receive and an outer FRI proof"]
fn prove_batched_receive_in_circuit() -> Result<()> {
    let input = with_payment(|mut recipient, records| {
        let grant = recipient.grant;
        let engine = recipient.engine;
        let t = Terms::parse(grant, &records.request)?;
        ensure!(
            recipient.pending_request() == Some(records.request.as_slice())
                && t.recipient == recipient.owner.slot
                && t.opening == recipient.state.head
                && t.recipient_prefix == request_prefix(&recipient.state, false)?
        );
        let (bound, payment) = authenticate_transfer(
            &grant.entry(t.sender)?.key,
            t.payment(grant),
            &records.request,
            &records.payment,
            PROOF_LIMIT,
        )?;
        let sent = engine.test_batched_statement(&payment)?;
        ensure!(sent.op == SEND && sent.slot == t.sender && sent.tag == t.tag(grant));
        let peer = bound.verify(grant, &sent, t.delivery())?;
        guard_capacity(&recipient.state, false)?;
        ensure!(recipient.state.op == BOOT && recipient.balance == 0);
        // Retry the exact authorized intent using the signer's retained halves,
        // with fresh polynomial masks. No Lamport key signs a second message.
        let bootstrap = Step::empty(BOOT, 0, 0);
        let boot = relation::Intent::new(grant.root(), &recipient.owner, bootstrap, None, None)?;
        ensure!(boot.statement == recipient.state);
        let prior_signature = recipient.signer.authorize(0, boot.message())?;
        let prior = engine.prepare(&recipient.owner, &bootstrap, None, None, &prior_signature)?;
        let local = engine.test_batched_parent(prior, &boot.statement)?;
        ensure!(engine.read(&payment).is_err() && engine.read(&local).is_err());

        let receive = Step {
            op: RECEIVE,
            balance: recipient.balance,
            amount: t.amount,
            fee: t.fee,
            peer: t.sender,
            opening: t.opening,
            nonce: t.nonce,
        };
        let intent = |step| {
            relation::Intent::new(
                grant.root(),
                &recipient.owner,
                step,
                Some(&recipient.state),
                Some(&sent),
            )
        };
        ensure!(
            intent(Step {
                amount: 8,
                ..receive
            })
            .is_err()
        );
        ensure!(intent(Step { fee: 0, ..receive }).is_err());
        ensure!(
            intent(Step {
                opening: sent.head,
                ..receive
            })
            .is_err()
        );
        let credit = intent(receive)?;
        let signature = recipient
            .signer
            .authorize(credit.statement.seq, credit.message())?;
        let (proof, verifier) = engine.test_batched_receive(
            [&local, &payment],
            &recipient.owner,
            &receive,
            &signature,
            &credit.statement,
        )?;
        let approvals = recipient.approvals.seal(
            Delivery::Credit(&peer),
            &recipient.key,
            &credit.statement,
            &[&Sha384::digest(&records.payment), &proof],
        )?;
        let context = t.credit(&sent);
        let frame = context.pack(&proof, approvals.signature()?)?;
        let authenticate = |parent: &[u8]| {
            authenticate_transfer(
                &grant.entry(t.recipient)?.key,
                context,
                parent,
                &frame,
                PROOF_LIMIT,
            )
        };
        ensure!(authenticate(&records.request).is_err());
        let (bound, decoded) = authenticate(&records.payment)?;
        ensure!(decoded == proof && engine.read(&decoded).is_err());
        let received = verifier.read(&decoded)?;
        ensure!(received == credit.statement && received.tag == relation::credit_tag(&sent));
        bound.verify(grant, &received, Delivery::Credit(&peer))?;
        println!(
            "signed_pair payment={} credit={} local={} receive_amount={} fee={} cyclic_rejected=3",
            records.payment.len(),
            frame.len(),
            local.len(),
            t.amount,
            t.fee
        );
        ParentInput::prepare(engine, records, frame)
    })?;
    independent_check(input, "recipient_credit_verified=true")
}
