# SoraFS market ISI findings

The Lean witnesses below concern the SorafsMarket models. Each finding gives the corresponding Rust implementation and the state or parameter values that distinguish the observed behavior from the intended property. Entries marked as observations have no witness theorem.

## One donated unit freezes an orderbook lock and the whole market

**Reproduced** on 2026-12-01 at 87642c4f2a: the same cancellation succeeds without a donation and is
refused after an unrelated account sends one unit to the lock ("native orderbook custody balance does
not match its asset-lock record"). The market-wide refusal rests on the existing test
`matching_rejects_divergent_parent_custody_before_any_multi_fill_mutation`.

A bid is active and its custody account holds exactly the recorded remainder. Any account transfers one unit of the fee asset to that custody account. The address is derived from the order identifier, and the transfer kernel refuses credits only to SCCP, FX corridor and bond-vault accounts. Every reader of the lock then requires the balance to equal the remainder exactly. Cancellation, expiry and matching refuse. Matching validates every active bid before it plans, so no other pair of the market can match either. A channel lock in the same state refuses every settlement receipt. No instruction can remove the surplus, so the owner's funds, the provider's credit and the market stay blocked. [Lock witness](../Iroha/Isi/SorafsMarket/Book/Dust.lean#L9) · [Cancellation](../Iroha/Isi/SorafsMarket/Book/Dust.lean#L32) · [Matching](../Iroha/Isi/SorafsMarket/Book/Dust.lean#L42) · [Receipts](../Iroha/Isi/SorafsMarket/Book/Dust.lean#L56) · [Reaching the state](../Iroha/Isi/SorafsMarket/Book/Dust.lean#L67) · [Lock reader](../../../crates/iroha_core/src/smartcontracts/isi/escrow.rs#L549) · [Partition](../../../crates/iroha_core/src/smartcontracts/isi/escrow.rs#L856) · [Settlement](../../../crates/iroha_core/src/smartcontracts/isi/escrow.rs#L1126) · [Market-wide check](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs#L1755) · [Destination guards](../../../crates/iroha_core/src/smartcontracts/isi/asset.rs#L8646)

**Proposed fix.** Require `custody balance >= remaining` in the three readers and pay only recorded amounts, or refuse user credits to native escrow custody. Either way, return any surplus at close. Test a one-unit donation before each of match, cancel, expire and receipt.

**Reliability selection.** The readers accept custody that covers the recorded remainder and pay only recorded amounts. A surplus stays in the custody account.

## Raising a fee ceiling blocks matching of older bids

A bid is admitted while the policy fee ceilings are zero, so it locks exactly price times quantity. A later policy raises the ceilings, and an ask with a one-percent taker fee is admitted. Their trade needs more than the bid locked. The matcher's plan then fails on this pair and refuses the whole instruction. The plan has no rule that skips a pair, so one such bid at the top of the book blocks every other crossing pair. The theorem uses a price of `100·k` nano-XOR, for every positive `k`. [Witness](../Iroha/Isi/SorafsMarket/Book/PlanFacts.lean#L132) · [Plan refusal](../Iroha/Isi/SorafsMarket/Book/PlanFacts.lean#L92) · [Underfunded pair](../Iroha/Isi/SorafsMarket/Book/PlanFacts.lean#L98) · [Bid requirement](../../../crates/sorafs_manifest/src/orderbook.rs#L854) · [Refusal](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs#L2339)

**Proposed fix.** Bound the fees of a trade by the ceilings recorded at the bid's admission, or exclude a pair whose trade escrow exceeds the bid's remaining custody from the crossing rule and continue with the next pair. Run a policy rotation between the two admissions.

**Reliability selection.** The fees of a trade are fitted to what the bid locked, so a later ceiling cannot block an older bid.

## A PDP outcome is decided by whoever archives the proof first

The proof is signed by the provider. The archive around it, which carries the decision, is signed by nobody, and neither the challenge issuance nor the proof content is checked. Whenever the genuine accepted archive of a challenge is admissible, any registered account can submit the same proof with the decision rejected as invalid and zero sampled bytes. The challenge identity is then consumed and the genuine archive is refused. Reachable states never replace an outcome, so this is permanent. The theorem assumes that the stored form of the reclassified record passes the record check, whose rules the reclassified archive satisfies in Rust. The same gap lets a provider archive its own acceptance for a challenge that no scheduler issued. [Witness](../Iroha/Isi/SorafsMarket/Outcome/Reachable.lean#L130) · [Preparation](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs#L491) · [Handler](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs#L1217) · [Archive validation](../../../crates/sorafs_manifest/src/pdp.rs#L1109)

**Proposed fix.** Require the provider-scoped recorder permission for every PDP archive, or a governed scheduler signature over the complete archive, and bind the challenge to a stored issuance. Submit a reclassified archive before the genuine one in a test.

**Reliability selection.** Every PDP archive needs the provider-scoped recorder permission. The challenge is still not bound to a stored issuance, so the recorder is trusted for that. Rust test: `sorafs_reliability_only_the_recorder_decides_a_signed_pdp_proof`.

## A moderation appeal that misses its sortition or activation deadline never ends

An appeal is registered and its sortition deadline passes, or it is selected and its activation deadline passes. Both instructions refuse afterwards and no instruction terminates the appeal. Its record keeps the appellant, the jurors and up to 256 excluded accounts referenced, so these accounts cannot be unregistered. Anyone can create such an appeal and choose the exclusions. [Sortition](../Iroha/Isi/SorafsMarket/Moderation/Sortition.lean#L148) · [Activation](../Iroha/Isi/SorafsMarket/Moderation/Activate.lean#L98) · [Stuck appeal](../Iroha/Isi/SorafsMarket/Moderation/Findings.lean#L58) · [Sortition handler](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs#L3651) · [Activation handler](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs#L3916) · [Retained references](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs#L1128)

**Proposed fix.** Let the expiry instruction terminate appeals whose sortition or activation deadline has passed, release the round's references and free the appeal key. Expire an unselected appeal and an unactivated selection in tests.

## Appeal intake is free, unbacked and can be captured

The intake records a deposit lock and a proof-token digest that no table confirms. Any registered account can name another appellant's digests first; the real appeal is then refused as a duplicate. The anchor schedule holds 1,024 entries. A permissionless intake adds one, and an entry leaves only when its registration deadline passes. While the schedule is full, every new appeal is refused. [Unbacked deposit](../Iroha/Isi/SorafsMarket/Moderation/Findings.lean#L12) · [Captured deposit](../Iroha/Isi/SorafsMarket/Moderation/Findings.lean#L20) · [Captured token](../Iroha/Isi/SorafsMarket/Moderation/Findings.lean#L32) · [Full schedule](../Iroha/Isi/SorafsMarket/Moderation/Findings.lean#L45) · [Handler](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs#L3313)

**Proposed fix.** Fund the deposit from the appellant's balance inside the instruction, bind the token digest to the appellant's account, and bound the schedule per account rather than globally.

## A completion signer's policy lineage restarts after a revocation

A provider's completion authority at policy revision 2 is revoked. A new authority at revision 1 under the same policy identifier is accepted, because the successor rule compares only with a stored, unrevoked record. The witness installs revision 1, rotates to revision 2, revokes, and installs revision 1 again with the rotated-out signer. The same rule allows a detour through another policy identifier. [Witness](../Iroha/Isi/SorafsMarket/Replication/Authority.lean#L146) · [Successor rule](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs#L1198) · [Set](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs#L1239) · [Revoke](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs#L1291)

**Proposed fix.** Keep the highest accepted revision per provider and policy identifier across revocation and compare every new authority with it.

## The PoP revocation list is full after 4,096 revocations

The published list is cumulative and its validation bounds it by 4,096 entries. Once the active list has 4,096, every publication is refused, because it must contain all existing entries and at least one new one. Credentials can no longer be revoked. [Witness](../Iroha/Isi/SorafsMarket/Pop/Reachable.lean#L128) · [Bound](../../../crates/sorafs_manifest/src/pop_credentials.rs#L40) · [Check](../../../crates/sorafs_manifest/src/pop_credentials.rs#L485)

**Proposed fix.** Commit revocations to an accumulator or a per-batch table, or drop entries whose credential has expired when a new list is published.

## A decided provider-governance action can never be proposed again

**Not reproduced** for reconsideration of rejected provider admission and renewal. On 2026-12-02, `isi_findings::rejected_provider_admission_and_renewal_can_start_same_content_successors` seeded a rejected committee attempt for each action. An authorized manager created an active successor with the same content, the predecessor stayed rejected, and the retained proposal returned to Proposed. The bonded-citizen test also confirmed the original proposal instruction refused direct resubmission and preserved the rejected record. The model covers resubmission through the original proposal instruction and omits the successor-attempt instruction. The executor test `isi_findings::decided_provider_governance_action_can_start_a_successor_attempt` covers an execution-failed ownership action. The test ran in the shared checkout at `46bf38daa8`.

The historical log `../../../artifacts/isi-findings-20261201/current-test.log` is outside the tracked checkout.
The review cited `world.rs:9343` for [successor admission](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L9330).
The tracked tests cover [rejected admission and renewal](../../../crates/iroha_core/tests/isi_findings.rs#L1350)
and [failed ownership execution](../../../crates/iroha_core/tests/isi_findings.rs#L1115).

The proposal identifier is the fingerprint of the action. Once a proposal with this identifier has left the proposed status, a second proposal of the same action is refused. Production code never removes proposals. The Lean witness establishes refusal through this proposal instruction. A manager can reconsider the retained content through the attempt instruction while the retry budget permits. [Witness](../Iroha/Isi/SorafsMarket/Admission/Propose.lean#L123). The original `world.rs:3512` and `world.rs:3733` references correspond to the [proposal handler](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L3526) and [status check](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L3747).

**Proposed fix.** Derive the identifier from the action and a proposal epoch, or allow a new proposal after a terminal rejection or expiry.

## A provider can issue 65,536 stream tokens in its lifetime

The operation journal admits 65,536 reservations for one provider and the counter is never reset. At one token per second the provider is exhausted in about 18 hours. Every later reservation is refused, whatever custody does, and expired reservations count. [Witness](../Iroha/Isi/SorafsMarket/Token/AuthorityCheck.lean#L220) · [Bound](../../../crates/iroha_core/src/query/stream_token_authority.rs#L26)

**Proposed fix.** Retain a bounded window of operation rows behind a digest chain and count live rows only, or raise the bound to the fence range and charge for retention.

## A maximal key generation makes a custody revocation permanent

A custody policy may set the signer key generation to any larger value, including the maximum `u64`. A changed key needs a larger generation, so after that the key can never change, and revoking it removes the provider's stream-token signer permanently. Custody also has 8,192 normal revisions in total. [Witness](../Iroha/Isi/SorafsMarket/Token/CustodyCatalog.lean#L152) · [Generation rule](../../../crates/sorafs_manifest/src/signer/custody_control.rs#L134) · [Revision bound](../../../crates/iroha_data_model/src/sorafs/stream_token_custody.rs#L21)

**Proposed fix.** Accept only the adjacent key and policy generation on a change.

## Observations

- Every numeric debit scans and revalidates all moderation challenges ever stored; they are never pruned, and one unreadable record blocks all debits. [Scan](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs#L1456) · [Call site](../../../crates/iroha_core/src/smartcontracts/isi/asset.rs#L7155)
- Matching and maintenance load every order ever stored, not only active ones. [Loader](../../../crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs#L1480)
- A settlement receipt identifier is chosen by the provider and is unique across all channels, so one provider can occupy another's identifier.
- Rebinding a provider's owner leaves its admission with the former owner. Renewal then refuses and no new admission is possible while a head exists. [Owner change](../../../crates/iroha_core/src/smartcontracts/isi/sorafs.rs#L1071)
- A reserve withdrawal that is pending across a policy rotation can only be rejected.
- Gateway admissions, contexts, leases, terminals and token identities are permanent rows without a pruning rule.
