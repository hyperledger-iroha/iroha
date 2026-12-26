# Findings

Defects that the instruction models exhibit, one file per family. Each entry names the Rust location,
a concrete triggering state, the theorem or counterexample that shows it and a proposed fix. The
theorems are about the models. Each dated result states the execution path it covers. **Pending** means
the available evidence leaves the claim open. The runtime retirement experiment is pending.
**Admission checked** records an executor decision before native dispatch. **Helper evidence** records
an observation at the named Rust API. **Source review** records a code observation. Baseline handlers are frozen: an entry marked
**Fixed** names the release addition that fixes it, and a root is exposed until its governance
activates that addition.

The historical review at `46bf38daa8` covered 90 findings and a 19-test Cargo run.
Its report (`../../../artifacts/isi-findings-20261201/REPORT.md`) and run logs are outside
the tracked checkout. The family notes below preserve the dated observations.
The [executor tests](../../../crates/iroha_core/tests/isi_findings.rs) show the current checks.

## [account](account.md)

- Controller replacement moves a permanent reserve out of its custody protection
- Controller replacement strands accounts named by committed policy or configuration — **Partly corrected** (fee and staking policy accounts)
- Controller replacement leaves escrow parties with the predecessor
- Controller replacement leaves RWA ownership with the predecessor

## [asset](asset.md)

- A payment fee can have the wrong local post-balance when its two keys coincide
- Daily-limit delegation can clear weekly and monthly controls

## [custody](custody.md)

- Social reward funding and escrow obligations can share a balance
- FX rate conversion has a partial numeric constructor

## [finance](finance.md)

- A filled DeFi intent can violate the owner's terms
- RWA merge skips the configured metadata size limit
- Reassigning a binding leaves its former UAID indexed
- The even-sample oracle median can lie outside the sample range
- Reduced dispute resolution requests a penalty that the verifier rejects
- Oracle distance depends on signed-overflow handling

## [game_amx_kaigi](game_amx_kaigi.md)

- A relay of an expired route can retire or rotate its key, and the state no longer restores — **Reproduced** (handler and restore decoder).
- A host can end a call before its latest health report, and the state no longer restores — **Reproduced** (handler and restore decoder).
- Health of a retired relay can be reported, which orphans its feedback — **Reproduced** (handler and restore decoder).
- A receipt can register an account ID again that a rekey gave up, which locks the present account out of its calls — **Source review**, **Fixed** by `iroha.kaigi.sessions.v1`.
- A certified AMX Commit can be refused by the destination's transfer policy
- Cancelled game transfers exhaust a world's identity retention
- A plain export to a root with reserved transfers strands the unit
- Joining a free game with equipment may retain a removed wallet (latent) — **Not testable here** (requires a qualified equipment adapter).
- A deferred game settlement may keep maintenance charges

## [governance](governance.md)

- A juror of an anonymous Parliament attempt can take its citizenship bond back
- Bond and citizenship custody is an ordinary account, and citizen records do not retain it
- One juror can veto any proposal by withholding its ballot (plain timed-OVN path)
- Musubi Parliament instructions cannot succeed
- Anonymous attempt creation is free and takes a capped slot
- A committed provenance policy does not bind runtime-upgrade proposals
- The unlock sweep destroys restitution claims

## [nexus_musubi_identity](nexus_musubi_identity.md)

- A fee-sponsor spend lease has no maximum lifetime and cannot be removed
- Sponsored fee charges ignore capacity locked by live leases
- The pooled sponsor custody balance has no source guard
- A program whose sponsor is the custody account can be funded from nothing
- A funded program that cannot activate keeps its vault forever
- Anybody can spend the endorsement of a pending domain registration
- A revoked manifest's AXT policy can stay in force
- Publishing a manifest ignores its activation and expiry epochs
- A revoked or superseded manifest can be published again
- Account registration can squat opaque identifiers
- Revoking an identifier does not consume its receipt
- `phone#retail` belongs to whoever registers it first
- Removing a Musubi package member leaves its invitations open

## [privacy](privacy.md)

- Active X.509 records can exhaust their revocation capacity
- An active confidential parameter record can have an empty effective interval
- Generic proof verification does not consult the registered proof-size limit

## [registry](registry.md)

- Multisig registration rekeys an identity that nobody proved to control (fixed) — **Reproduced** (four-validator baseline).
- Any account may change the TTL of an existing multisig registration (fixed)
- Initial executor denies issuer-only retail enrollment (**Reproduced**)
- First direct permission insertion reports pre-existing membership (confirmed at the helper boundary)
- Domain retirement retains asset-definition aliases (**Reproduced**)
- Account removal keeps escrow parties and native multisig rows
- A universal identity belongs to whoever registers it first

## [runtime](runtime.md)

- A registered obligation over a retired implementation stops block production
- Overlapping containments leave a restriction without a lease
- A disabled consensus key returns
- Rotation does not bound the old key from above
- An executor upgrade replaces parameters that only SetParameter may change
- Any account can block every executor upgrade
- MaxBlockBytes is not checked against the signed availability layout

## [soracloud](soracloud.md)

- Version changes leave the published runtime row behind
- Version changes leave application topologies behind
- Consuming a training artifact breaks its registration projection (permanent) — **Reproduced** (restore decoder).
- Wallet request ids are free text but restore requires a derived id (permanent) — **Reproduced** (restore decoder).
- Rolling back an Inrou service strands its placement
- The promotion gate can be bypassed
- A refund cap can close a shared-lease window to new members
- Shared-lease proration ignores the asset's numeric specification (**Reproduced**)
- A former reporter keeps accruing egress allowance
- Hosted-lease balances are declared, not paid
- Wallet approval does not re-check the per-transaction limit
- The decryption authority policy is supplied by the requester

## [sorafs_market](sorafs_market.md)

- One donated unit freezes an orderbook lock and the whole market — **Reproduced** (cancellation).
- Raising a fee ceiling blocks matching of older bids
- A PDP outcome is decided by whoever archives the proof first
- A moderation appeal that misses its sortition or activation deadline never ends
- Appeal intake is free, unbacked and can be captured
- A completion signer's policy lineage restarts after a revocation
- The PoP revocation list is full after 4,096 revocations
- A decided provider-governance action can never be proposed again — **Not reproduced** for same-content reconsideration after rejection or execution failure.
- A provider can issue 65,536 stream tokens in its lifetime
- A maximal key generation makes a custody revocation permanent

## [sorafs_pin](sorafs_pin.md)

- Renewing a capacity declaration can permanently refuse telemetry (high) — **Not reproduced** for permanence after funded expansion.
- One repair worker can strand a task and prevent its slash (high)
- Retired manifests keep their alias name for ever (high)
- Same-second re-approval rewrites an alias binding without authority (medium)
- Anyone can exhaust a manifest's successor budget (medium)
- Capacity telemetry is not bound to consensus time (medium)
- SoraDNS publication ignores the council threshold and current signers (medium, genesis only today)
- Caller-supplied epochs can record an expired or future alias binding (lower severity)
- Saturated content chunk reference counts can lose references (lower severity)
