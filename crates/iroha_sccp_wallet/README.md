# SCCP wallet source contract

`flow` owns the closed action/chain/phase vocabulary. `journal` retains each original signed
submission and its source evidence before recording the dispatch marker. CLI adapters in
`iroha_cli/src/sccp/flows.rs` verify the retained network, authority or destination and semantic
intent before recovery. Keys and transport authentication headers are runtime-only.

Journal selectors retain their original native directories across clones, child selection,
record reads and empty-step recovery. Private keys and records require single-link regular
files: Unix uses owner-only modes, and Windows uses protected current-owner access control.
The shared filesystem owner rejects reparse points and changed custody. A malformed or
foreign discovery hint restarts discovery. A second hard link or a symlink at the hint
path stops recovery even when its contents would otherwise be valid. The Windows suite
exercises these outcomes separately and requires real file symlink creation.

A crash before or after dispatch leaves the same original pending. Ordinary recovery observes
only. Explicit `--rebroadcast` reconciles first and may resend only the identical signed bytes;
it never changes a nonce, seqno, fee or proof. `flow::drive_step_guarded` asks a refusal-only
guard again before the first dispatch and every rebroadcast; burns re-run their pre-burn guard
there, and a refusal sends nothing and writes no dispatch marker. `--retry` prepares a new attempt
only after a known failed outcome, a confirmed pending settlement, or observed progress of a paid
TON recovery. Confirmation polling uses the original nested client configuration.

`pure::evm::EvmFeeCapsV1` bounds what one EIP-1559 transaction may charge its payer; the CLI
refuses an endpoint quote above the `[sccp.fee_caps]` caps before signing or journaling it.
`pure::preflight` bounds the selected World cut to a few blocks behind the authenticated tip, and
`pure::ton_address` accepts TON recipients only with a valid user-friendly checksum.

A confirmed Taira instruction is distinct from final settlement. Final message status records
release, bounce, refund or stranded custody separately. TON transfer completion requires the
exact successful event and shared source-chain proof. Its bounded linked-history cursor is a
four-KiB mutable hint bound to the original operation; corruption restarts discovery and cannot
authorize dispatch or completion. Deadline expiry with unknown execution remains pending. A terminal effect or maintenance
progress cannot free a still-live wallet envelope: completion also requires the original
wallet sequence to have advanced, and retains those observation coordinates.

`ton-retry` funds an existing immutable minter recovery id. Its retained row commits the original
cause; a changed or deleted row only supersedes that maintenance attempt. It does not establish
mint or burn completion. Deployment journals retain the first authenticated committee pin so a
restart cannot silently select a newer generation and deploy another address.

Finalization and independent committee upkeep share the same bounded journaled checkpoint and
newest-control sequence. Each invocation completes at most three prerequisites before retaining
progress for the next invocation. `finalize --emit` exports the next verified unsigned request
and signing hash (EIP-1559 bytes or the v5r1 request BoC), without loading a private key or sending.
Omitted RPC arguments use the nested client's endpoint lists, request deadlines and runtime
secret-header files; explicit lists replace only the public endpoint selection.

Tests cover the marker-before-send crash, lost response after dispatch, exact-byte replay,
semantic chain/phase refusal, terminal-evidence requirements, retained deployment identity,
discovery corruption and foreign-operation hints, and wallet envelope/recovery-row encodings.
