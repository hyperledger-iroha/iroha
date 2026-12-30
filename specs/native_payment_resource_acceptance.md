# Native payment resource acceptance

The canonical ceilings remain in [zk_resource_contract.json](zk_resource_contract.json).
The maximum native payment fixture is
`native_payment_network::resource_bound::fixed_maximum_payment_and_rejection_survive_http_rs16_kura_and_receipt_recovery`.
It is an explicit real-process test; source or component passes alone do not qualify it.

## Exact shape

The committed signed-transaction cap is 10,485,760 bytes. Admission measures the
canonical Norito frame: 40 header bytes, native archived-payload alignment padding,
and the signed bare payload. The SDK HTTP and workflow identity owner instead retains
the canonical V1 wire: one version byte plus that same bare payload. The test measures
both and asserts `frame = wire - 1 + 40 + padding`; it never silently treats the two
lengths as equal. The network fixture counts the canonical serializer and
materializes the V1 wire. The exact and first-over unit test also compares the
count with both fully encoded Norito frames.
The fixed resultless block payload cap is 16,777,216 bytes, with
65,536 bytes reserved by global selection, leaving 16,711,680 bytes for selection.

The fixture creates a genuine single-movement `SettleAtomic` with ordered signed
`reconciliation_text_00`, `reconciliation_text_01`, … metadata values. Each JSON value
stays within the existing 1 MiB limit, including its string quotes. The intent schema
binds every entry into the signature and intent hash and carries the entries in the
verified settlement receipt. A probe uses `target - 8192` total text bytes, measures
the actual signed frame, adds the exact remaining difference without changing the
number of chunks, and asserts that the result is exactly the fixed cap. The fixture requires absent nonces for stable signing geometry, and checks
the exact signed extent again on every certified and cold-stored carrier. Another
complete signed request is exactly one framed byte larger. No proof is padded, no alternate serializer is installed, and no allowance is raised
for measurement or execution. The numeric signed-frame cap stays independently pinned.

## Required observations

The existing four-validator paid-payment fixture supplies its signed genesis with
the committed `root_fees_v1` policy and account funds. Its existing local disk custody allowance is
1 GiB; this is inherited unchanged, not the unspecified default host budget. The
added test changes only the logger to JSON for the existing signed-RS16 process
observation parser. The ordinary case retains its original
configuration; the maximum test does not change transaction, proof, block or memory caps.

The first excess byte receives the exact permanent Torii admission envelope from each
peer, including its unique Norito content type and reject code, exact canonical body
and absence of a retry hint. It is refused before the queue and therefore cannot
legitimately exercise block, RS16 or Kura admission. The test sends the SDK-signed
canonical wire through the existing HTTP route;
this direct HTTP negative preserves the structured envelope that the SDK submit report
currently erases into display text. Account balances and height remain at genesis.
The public model byte predicate, SDK preparation/signing and Core admission also test
exact and one-over shapes. This is not a typed high-level SDK submission-refusal check.

Two actual maximum-size payments then execute: one rejects for insufficient principal,
and one moves 250,000 units. The existing rejected-payment verifier authenticates the
precise failed execution and its actual one-unit fee; it refuses a successful payment
receipt. The successful SDK operation must return the complete metadata and actual
fee receipt and credit the bank inbox once. Exact balances require two fee burns and
one principal movement; admission refusal is never called an included rejection.
Each live and cold-stored certified output also binds its fee to the original signed
input, checks the actual fee schedule (base one, all variable rates zero, one native
instruction), and requires the original success or exact principal-insufficiency error.
The expectation is independent of balance differences.

The inherited Global fixture authors these rates through a `SetParameter` instruction
for `root_fees_v1` in signed genesis. Ordinary paid execution uses the committed root
fee policy; the source-bound receipt assertions retain the exact one-unit charges.
This fixture alone does not qualify policy updates, independent data space fees, or
the remaining F.4 validity-policy work.

Each peer supplies a genesis-rooted finality proof for both original carriers. The test
requires one exact input per block, the exact signed-frame size, bounded actual
resultless payload, equal certified decision contexts, and existing local RS16 logs
showing original signed row custody/reconstruction before application. These logs are
source-bound process observations, not remote Byzantine transport proofs.

Read-only checks run on at most two validators at a time. Each starts with
an empty decision history derived from the authenticated genesis and verifies
H1 through H3 in order. Live row evidence must belong to the same process run
before and after reading its bounded log prefix. Each stopped store receives
another independent proof walk. After restart, each validator must answer a
fresh challenge before SDK recovery begins. Recovery pairs the success on one
validator with the rejection on the next, wrapping from the last to the first.
Every validator checks both carriers. Each journal, finality store and bank
inbox has only one user at a time. The test reports cumulative elapsed
milliseconds by phase, including State readiness and challenge verification,
all measured against the original deadline.

The native verifier prepays the deep storage that can survive a decoding stage.
It covers signed genesis, two result schedules, two three-slot prefixes and
two verifier authorities. Each result schedule can retain five committees,
including the boundary successor and preparation, and two bounded bond quantities.
Genesis and the projected schedules check actual committee and proof vector
capacities before retention. The original result, transaction and inherited
Norito limits still apply to every decode. The smaller 33,312,848-byte graph
budget must refuse both maximum outcomes while serving ordinary intervals.

After all peers stop, the existing read-only Kura owner loads both original canonical
frames. A fresh independent verifier rechecks their certificates, original transaction
identities, decision contexts and opposite execution outcomes. It compares the
decoded header of each stored frame with the independently authenticated live
header. The RS16 check compares the signed payload length with the exact
resultless length already measured on that verified block. All four processes then
restart from the same stores. All public payment restart cases require each
stopped validator's retained signed genesis and reuse its original configuration.
Each restarted validator must sign a fresh
challenge over its current tip. The fixture verifies that decision against
the validator's previously authenticated prefix and checks the exact signed
payment and fee again. New SDK/journal/inbox instances recover the original
success and rejected identity, preserve the complete metadata, and refuse a second
customer credit. The final height stays three, with no successor or unrelated traffic.
Network awaits, including the intermediate shutdown and process-ID lookup, use one
original finite deadline. Synchronous encoding, queries and local Kura/log reads are
checked against that deadline; local file operations are not preemptible. The test
cannot return success after expiry. Cleanup still runs after a failure.

The maximum carrier exceeds the signed World route's per-block working set.
At each shutdown the fixture opens peer zero's store read-only and replays
a fresh isolated Strict copy from the original genesis. It checks the entire
receipt and allowance inventories, the exact original carrier, 250,000
remaining units, account balances and both supplies. The pre- and post-restart
checks bind to the same H3 decision and receipt authenticated on every peer.
Submission and SDK recovery each finish and release their call frames before
the corresponding Strict replay starts. The replay returns before the fixture
opens the resulting State view. Both replays share the original 120-second deadline.

Successful `native_payment_audit` lines distinguish signed World reads
(`source=world`) from the maximum case (`source=finality_cold_replay`).
The latter has four peer observations and one independent reconstruction of
their common decision per phase. The `original` and `reverse` fields identify
the signed transactions. The `original_receipt` and `reverse_receipt` fields
hash the complete verified settlement receipts. An absent transaction or
receipt prints `none`. A missing allowance prints `remaining=none`.
An exhausted allowance prints `remaining=0`.

## Return accounting at the idle tip

The ordinary paid and two-gateway cases check the original allowance against
all four signed World snapshots before and after restart. The ordinary paid
case also replays a Strict copy of one stopped store at height two and
compares its only receipt with the authenticated SDK receipt. Both it and
the maximum case finish parsing configuration before constructing World,
then release construction temporaries before replaying signed genesis.
These checks use the default test stack.

The ordinary paid case also covers the recipient's push notification.
The recipient registers one device with one validator before the payment.
A local APNs stand-in receives the payment's delivery and withholds its
acknowledgement until every validator has stopped. The stopped store must hold
that one unacknowledged job, bound to the original transaction, account and
device, beside the published height-two cursor. After restart the same
validator must send the identical job again and drain its queue once
acknowledged. The chain stays at height two throughout. Delivery of a
notification is not payment evidence: the bank credits only from the
verified receipt. The controller-rotation and two-gateway cases register
no device.

In the controller-rotation case the recipient has permission to replace the
original payer's controller. The recipient spends its one fee unit for the
replacement at height two. The SDK refuses the old payer's request under the
new key. A separately authorized payment moves 250,000 units at height three.
Each validator must authenticate both executions, the two distinct fee payers,
the absence of both balances under the old identity and the new owner's only
receipt and allowance. The bank reopens its inbox after restart and refuses
a second credit.

A connection failure or timeout during a snapshot read permits one fresh challenge
to that same validator within the original 60-second read deadline. The
read never resubmits a transaction. Invalid attestations and mismatched
state fail immediately. The competing gateway's carrier may be unresolved
or included at height two or three. If
included, it must carry the exact second signature and a fee-free replay
of the original success. The insufficient-funds case verifies absence of
both a settlement receipt and an allowance after each paid rejection.
It watches every validator for at least three seconds per idle check.
The last complete round may cross that minimum, subject to the same
finite workflow observation budget for the whole check.

The four-validator `native_payment_network::full_return::` cases exercise a
250,000-unit full return and a 150,000-unit partial return on separate networks.
Each checks the original 250,000-unit allowance at height two and its exact
remaining principal (zero or 100,000) at height three. The signed World read
binds the original transaction and remaining amount to the same certified cut
as the account balances and fee supply. It verifies the complete receipt set
and checks that the reverse payment never opens a second allowance. All peers
must agree before and after restart. Recovery must preserve both successful receipts, both one-unit burns
and the single customer credit without a successor block.

The certified-chain fixture in `native_payment_receipt.rs` also gives the
receiver excess funds, races duplicate and conflicting parts with over-limit
returns, then consumes the final 100,000 after restart. It compares the ledger,
receipts, fees, allowance and execution results through replay. A further
one-unit part must fail even with spare receiver funds. Replay compares the
complete set of allowance rows, including exhausted rows, and both asset supplies.

The fee rollback case uses the fee asset for the payment itself. An attempt
to spend all 102 units leaves no balance for the success fee. After rollback
the payer has 101 and there is no receipt or allowance. After restart a
100-unit payment succeeds. A signed full return then exhausts the receiver's
fee balance and fails in the same way. Only its rejection fee survives.
The receiver keeps 99, the original receipt stays intact and the full 100
remains returnable. These certified-chain cases provide separate evidence
from the four-process and maximum-size runs.

## Remaining private maximum boundary

The native payment above carries no confidential proof. It does not establish
X.2/P.20 private-settlement maxima. The private carrier ceiling is 4,194,304 bytes
of the complete canonical signed transaction frame, including its Norito header.
The V1 counting writer converts wire length through the checked canonical-frame
owner once; the policy and resource relations do not add that header a second
time. Including the global selection reserve gives 4,259,840 bytes, below the
10 MiB default transaction and 16 MiB block budgets. A compile-time alignment invariant
pins the supported native frame geometry; it is not broad hardware qualification.

Private admission is sourced from authenticated committed privacy policy, with
one bounded pending drain before activation. Default leg proof and canonical
capsule limits are 8,388,608 and 1,048,576 bytes, and the native bundle permits at
most 255 legs. Register reserves its original prospective Finalize/Abort frame;
generic resource coherence preserves the fixed 4 MiB continuation allowance and
sixteen signer slots. Local encrypted-sidecar count/byte capacity remains a local
custody refusal. The former private Nexus validity settings are removed; unrelated
node-local validity gaps remain tracked by F.4.

The existing private fixtures distinguish structural 255-leg carrier/codec tests,
conservative exact/first-over admission-envelope tests, genuine N=3 proving, and
the N=2/3/4/8/16 real-process release matrix. The matched workload owner explicitly
refuses N=255 because its required reimbursement would exceed the public control's
255 movements. These component tests do not establish a genuine maximum private
proof asset or complete exactly-4-MiB native settlement. Filling a proof or capsule
with arbitrary bytes cannot close that gap. Actual maximum private proving,
boundary refusal, verification, transport and cold recovery remain required P.20
qualification. The committed-policy migration also requires qualification against
the current combined candidate, rather than earlier network binaries.
