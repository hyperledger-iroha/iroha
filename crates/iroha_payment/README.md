# Durable workflows and native payments

`iroha_payment` owns the [workflow journal and execution rules](../../specs/zk_durable_workflow.md),
payment requests, original carrier checks, verified receipts, inbox credit and returns.
It also owns the signing and response checks used by the two network adapters.
The Rust SDK supplies its configured account, dispatch and query transport.
[`iroha_mobile_payment`](../iroha_mobile_payment/src/lib.rs) owns the C and JNI
payment sessions and enables the `mobile` adapter. It supplies an explicit
endpoint, direct signer and listener token. Neither adapter can record a
business completion from a transaction status alone.

On Android the native payment client verifies HTTPS server certificates and
hostnames against the Mozilla roots bundled with the bridge. It needs no
Java trust manager initialization. Updating that trust bundle requires a
bridge rebuild. Other platforms use their system trust stores.

Before either adapter probes the network, it verifies the signature, network,
authority and both journal digests against the original signed bytes. A
different binding returns `BindingMismatch`. Malformed bytes return
`NonCanonicalEncoding` and local resource refusals remain retryable.
The engine checks that the journal sequence can cover dispatch, cancellation,
reconciliation and verified receipt storage. It persists dispatch intent before
polling the prepared send. A failed intent write leaves the transaction unsent.
Recovery verifies
the candidate against an independently authenticated Global trust root.
The same account, network, terms and fees yield the same workflow identity
through either adapter.

Run `cargo test -p iroha_payment --features mobile` for the shared engine and
mobile transport. Cross-adapter tests live in `iroha`, session and handle
tests in `iroha_mobile_payment`, and C and JNI boundary tests in
`connect_norito_bridge`.
