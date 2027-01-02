# Kagami and Mochi developer experience

Status: localnet and contract deployment pass
end-to-end checks using both the standalone CLI package and an extracted Mochi bundle
on macOS ARM64, built unsigned with Cargo's release profile. Mochi's headless walkthrough
and native-window local startup, source deployment, calls, views, recovery and restart
also pass against its packaged runtime. Native Torii discovery uses signed genesis
and consensus proofs without a separate publisher. Official Taira attachment
remains unverified: its deployed account capability response includes a retired field
and a noncanonical signing-algorithm order rejected by the current client.
The disposable attachment check passes against a separately generated Sora Nexus
parent with funded faucet and account onboarding on loopback. The native macOS ARM64
window also verifies the selected child, parent confirmation and UI-initiated stop
after retrying the original child. Ordinary developer
localnets remain faucet-free; public remote profiles require HTTPS.
The wider native-platform and release gates below remain open. This first release
requires no backward-compatible command aliases, old wire layouts, or parallel
orchestration implementations.

## User contract

```sh
kagami localnet up
kagami dataspace up acme --network taira
kagami contract deploy hello.ko
```

These commands require no supplied TOML, prompts, source checkout, Cargo, Python,
shell scripts, or container runtime. For a network of separate machines,
`kagami node init --dir DIR` writes the validator, SoraNet transport and streaming keys to
`DIR/secrets/` and a starter `DIR/config.toml` (`data_dir = "."`) that names only the node's
key and listeners and includes `network.toml`. `kagami network create` checks the collected
`3f + 1` roster and proofs of possession, signs genesis with a fresh key and writes that
shared file (chain, roster, genesis and the consensus-bound sections the genesis was signed
with); every other node setting has a working default. Configuration and credentials are generated
in private managed storage outside projects. Every generated validator configuration, managed or
written by `kagami localnet generate`, names its node data directory (`nodes/peerN`) as `data_dir`:
the validator, SoraNet transport and streaming keys are owner-only files of that directory's
`secrets/`, state derives under its `state/`, and no configuration file holds a private key.
`kagami docker` renders such a bundle as Docker Compose whose containers mount each validator's
node data directory. Kagami is the CLI frontend; Mochi
is the desktop frontend to the same services.

The default localnet has four validators and a funded deployment-capable account.
It uses the existing `Standard` profile and completes the normal signed readiness
check on all four validators. Storage-service provisioning is not part of ordinary startup.
Fresh networks use OS-assigned loopback ports; retained networks keep their endpoints.
Before publishing a new managed global or private generation, the generator
authenticates the signed committee and consumes each validator's one-shot token
to install its initial Sumeragi safety record and installation log (§7.4).
An interrupted first launch can therefore reopen all four original stores.
Managed launches never assert key freshness. Missing stores or a leftover token
require operator investigation. Launch markers track process dispatch only.
The frontend keeps all eight sockets bound until its worker adopts them; the worker
retains them through validator startup and internal restarts. Starting a stopped
generation must reacquire its exact endpoints and fails if another process owns them.
An attached private data space has four local validators with owner-only application
data, works behind NAT, and publishes only authenticated commitments and certificates
to its parent. Restricted FullReplica lanes do not satisfy that privacy contract.
Contract deployment accepts `.ko`, `.to`, and existing Musubi packages. Without a
selected environment it starts the default localnet in the same invocation.

A managed context belongs to the enclosing git repository or Musubi workspace, so every
subdirectory selects the same network; `--workspace` selects another. Before a new generation
starts, the selected daemon checks its generated configuration with `--check-config`, so a
frontend and daemon built from different sources fail with that cause and retain nothing. A
generation that never became ready is replaced once the binaries change. A stopped standard
localnet moves to rebuilt binaries when the new daemon still accepts its signed genesis, and
keeps its ledger; otherwise `up` refuses and names `localnet reset`. Storage-enabled networks and
private roots stay bound to the binaries that created them.

## Optional managed storage services

`kagami localnet up registry --with-storage` explicitly creates a local network
with storage and package-registry services. These services support package
publication and registry-backed dependencies; `.ko`, `.to`, and local package
deployment do not require them. Existing generations retain their original
profile; startup never adds these authorities to an already signed genesis.

A storage-enabled localnet retains three distinct providers on peers 0–2, each with its own
credentials, native attestation history and retained CA/leaf identity. One network inventory owns
the reserve operations signer, reputation recorder, pricing and initial admission policy. Private
roots use the minimal `Standard` profile. Each provider has an original HTTPS listener; the shared
build-registry factory selects that exact provider and origin through fresh authenticated native
discovery. Both control and CAR clients validate its original CA, hostname and leaf, with the
original loopback address and port. Public remote discovery retains its public-address rules.
Prepared archive clients retain their exclusive build-registry discovery journal for their full
lifetime. Startup and Ready maintenance use an independent service-observation journal and lock;
both authenticate the original profile and fresh native finality. A build holding its archive
client therefore does not block the worker's bounded freshness observations.
Before challenging the validators, the worker opens all three original custody locks and
validates each provider's signing policy and identity. Each provider rechecks its complete
original profile, operation lock and certified Global scope before its first request. It validates the original profile again
before returning either an authenticated row or an unavailable result.
Each provider starts discovery at its own original validator and can use the remaining three.
If a row receives only explicit current-proof unavailability responses, the worker can
collect a fresh quorum and reread all three providers, for up to four rounds under the
original deadline. A validator can catch up while the quorum still certifies the same
block. The worker rejects a lower height or a different decision at the same height
and accepts only three complete rows from a single round.
Generation leaves token services disabled. The startup worker composes one reserve activation,
three independent funded provider/custody/gateway histories and one reputation policy through
their native owners. It promotes each signed compliance catalog and restarts all four owned peers
with the aggregate configuration. Every original transaction remains in the all-peer barrier;
a maximum-height observation floor never replaces those receipts. For each receipt, inactive
decode contexts join the four independent validator-local Applied reads before proceeding to
the next receipt. Every peer must confirm its exact hash and carrier height; all workers close
on failure, cancellation or expiry. Active caller decode budgets retain serial reads.
Reserve-policy finality is the common prerequisite. Each provider then retains its own strict custody, registration, funded
credit/capacity, ingest and gateway dependencies; there is no prerequisite from another provider's
gateway. Reputation follows all three gateways. Equal-block originals from different providers remain
distinct required transactions. Fresh histories may use three scoped, joined workers under the same
finite authorization and deadline, while resumed work and active caller decode budgets use serial
dispatch. Partial recovery validates each provider's frontier independently and refuses its later
material without a completed prerequisite. Funding absence checks reuse the held original profile
while retaining fresh child admission, locks and both parent checks on every ordinary result.
Active decode budgets and independently owned profiles retain full profile capture.
One shared epoch retains its original replacement limit;
parallelism creates no signing authority, budget extension or readiness from partial work.
Within that initial invocation, each admitted provider worker retries its own incomplete or
nonterminal operation under the same authorization and deadline, without waiting for another
provider's full chain. Terminal bootstrap failures stop that worker; every worker is joined.
Reopening a retained startup still uses serial dispatch. Within one joined advance, a new
purpose with no retained cursor may start finality verification from an authenticated immutable
carrier certificate owned by the same original network profile. This avoids replaying genesis
for every purpose. It still obtains a fresh independent quorum and current-state proofs; original
certificate custody is checked before and after observation, including error returns. Equal-height
certificates must identify the same native execution result; alternate valid quorum witnesses are
accepted. The scope ends after every worker joins and is never retained as current authority.
After an Applied hint, an operation's fresh native quorum may also supply its exact carrier.
Only an inactive decoder with no retained replay uses this handoff, and only when the observed
block is the immediate Global successor of the original certified checkpoint at height two or
above. The opaque native receipts must agree on network, chain, parent core hash, execution result,
Iroha parent and authenticated schedule. The actual replay file is still read first. Its absence
permits retaining the already observed checkpoint; original signed-wire and successful-output
membership are verified before carrier publication. This consumes the full native proof already
obtained through the fresh quorum and does not require a redundant second proof response. Missing
fresh observations still refuse. Existing replay, genesis parents, different heights, larger gaps,
active caller budgets and renewal keep independent bounded replay and its source failures.
Original profile custody and the original deadline close the handoff on ordinary failures too.
Fresh catalog activation also joins the three independent provider head/proof reads and catalog
promotions. Each phase checks that all catalog purposes are absent; existing purposes and active
Norito budgets keep ordered serial execution. Full live renderer validation remains exclusive
because it reopens shared bootstrap and custody owners; its deadline-aware guard closes before
catalog HTTP calls. Every worker joins before aggregate publication or failure, and renewal
retains serial execution. This combined path still needs native qualification. Reopen preserves each original finite interval, endpoint and profile;
it never upgrades a retained generation in place.
## Implementation goals

| ID | Owner | Required outcome | Completion evidence |
| --- | --- | --- | --- |
| DX1 | Native filesystem / SDK / daemon | One private filesystem boundary on Unix and native Windows; handle-bound reads, exclusive custody, durable journals and publication. | Native macOS, Linux and Windows tests for permissions, links/reparse points, path replacement, crashes and concurrent owners. |
| DX2 | `iroha_deploy` / Kagami / Mochi | Shared persistent local runtime, generated identity/configuration, authenticated local IPC, managed workspace contexts, `up/status/logs/down/reset`. | Four real peers start without inputs; repeated up and down/up retain identity, funds and contract state; only reset creates a new ledger. |
| DX3 | Musubi / contract deployment | Shared source/artifact/package deployment API and thin Kagami/Mochi callers with automatic aliases and exact journal recovery. | All three inputs deploy and execute; concurrent and ambiguous attempts preserve original signed transactions and charges. |
| DX4 | Core / Torii / data model | Independent private dataspace State, execution, storage and artifact scope using native Sumeragi and IVM. | Four-node private execution; cross-dataspace authorization tests; no private canary data in parent storage, routes, events, logs or transport. |
| DX5 | Deployment / Taira / finality | Governed self-service committee admission, testnet funding, native genesis and consensus-certificate bootstrap, outbound parent anchoring. | Fresh-wallet registration and attachment behind blocked inbound ports; exact instance, quorum, epoch, funding and replay verification. |
| DX6 | Mochi / release | Complete matching native runtime bundles and desktop actions over shared APIs. | Clean-install flows on macOS/Linux ARM64 and x86-64 and Windows x86-64, with no build tools on PATH. |
| DX7 | CI / runtime | Startup and deployment latency with truthful readiness. | Twenty-run p95: local startup <=30 s, remote attachment <=60 s, small contract deploy on a ready environment <=30 s. |

DX7 uses preinstalled release binaries, 8 CPU cores, 32 GiB RAM and SSD storage;
remote measurements include metadata/proof retrieval, a healthy funded parent
network and RTT <=100 ms. Timeouts preserve resumable state and never count as
readiness. There are no empty blocks or consensus bypasses to meet these targets.
Generated validators begin outbound dialing without a fixed initial wait and use
the normal authenticated connection and retry behavior.
Startup may submit its one signed readiness transaction after all four validators
have applied genesis, while their authenticated peer links finish forming.
The managed client caps automatic confirmation sleeps at the local 50 ms polling
interval. It retains the original deadline and reconciles uncertain submission
outcomes without sending a replacement transaction. Ready
requires that exact transaction to be state-resolved Applied on each peer through
explicit local status reads, followed by the complete four-validator mesh, within
the original deadline. A global fanout response does not prove an individual peer's
application. Failed startup retains its specific stage even when cleanup stops all
validators; an already Applied readiness transaction does not make that attempt Ready.
The private supervisor log records `managed_startup` milestones for each worker launch.
`elapsed_us` is cumulative from entry to foreground startup or to the worker, as
identified by `component`. Foreground milestones are buffered until the original
supervisor log opens. A refusal before that point creates no log. Worker milestones
separate program verification, service selection, validator launch, reserved listener
adoption, genesis availability, readiness submission, local Applied evidence and
peer connectivity. Only a fresh authenticated Ready response establishes success.
Launcher and daemon content checks overlap within each process. Both complete
before admission, with independent native custody and launcher-first error reporting.

On fresh global startup the launcher starts the daemon check under the operation
lock after validating both programs. The daemon builds its release catalog
concurrently with genesis preparation. It waits for a byte (`0x01`) and EOF on a
private pipe before opening the published configuration. The launcher releases
the check only for the validated generation's exact path, with the original
deadline. An abandoned preparation closes the pipe and reaps the child. The
ordinary successful JSON Ready check still precedes validator launch.

The genesis generator starts building its catalog while preparing node keys and files.
Managed preflight prepares the wire schema alongside its release catalog.
Each managed validator can prepare its release and privacy catalogs, wire schema and, when
MCP is enabled, the shared OpenAPI document during signed-input validation.
The original validation and readiness checks still own admission. A route's
MCP decision tests its unique method and path against the same projection
predicate used to enumerate the complete catalog.

Fresh managed localnets size the scheduler, Rayon and pipeline pools once per
generation using the host CPU count divided by four, clamped to one through
eight workers per validator. Retained networks keep their published settings.

The generator, daemon preflight and each validator build and check their own
release catalog. Each service projection takes one ordered inventory of its
predecessors, grouped by services profile. Consent, escrow and game capture
use that same projection, including the first eligible bundle in definition-ID
order. Within one build, multisig registration and SoraFS reliability resolve
identical instruction interface lists once per pass. Service and Stock
projections share immutable access lists.
When Stock replaces a table in existing owners, it detaches only the lists
that reference the old table.

The native ID dictionary indexes validated descriptor shapes by services
profile and shares lists and templates. The compiler reuses an ID only when
the entire reconstructed descriptor matches. Unused rows publish nothing.
For new or changed descriptors, the compiler validates and hashes each one
using the canonical encoder. A private pool of at most eight workers handles
independent projections in bounded batches. Publication and error selection
follow the original owner order, even when the checks run serially.

The dictionary in `crates/iroha_core/src/runtime/catalog/build_memo/` is a
Zstandard-compressed canonical Norito frame pinned by SHA-256 in `compiled.rs`.
It is compiled into the executable. No local cache is read or written at startup.
The parity test recomputes each stored ID and compares the full release against
a build starting with an empty memo. To refresh coverage after catalog changes,
run `cargo test -p iroha_core --lib --features iroha-core-tests regenerate_native_ids -- --ignored --nocapture`,
copy the printed digest to `SHA256` and run the `build_memo::compiled::tests` suite.

Foreground status and attachment control exchanges share their original caller deadline,
with at most two seconds per observation including native connection admission and fragmented
replies. Expired startup uses a separate bounded cleanup observation; an unanswered cleanup
request proves neither that the owner stopped nor that readiness completed within its budget.
After independently confirmed registration, new background relay turns use their normal
budget rather than the remainder of startup's budget. Restoring a confirmed registration
defers further anchoring to the next turn. Existing requests retain their original deadlines;
an expired unsigned preparation reports expiry without replacing its journal or signing again.

The `xtask mochi-latency` diagnostic collector records twenty fresh-state startup
attempts and separate ready `.ko`, distinct `.to` and local Musubi package cases;
its exact-twenty aggregator retains failed attempts and refuses to compute a
successful p95 from incomplete samples. `xtask mochi-latency-remote` invokes the
exact disposable eight-validator test twenty times, retaining separate attachment
and ready private-input durations plus whole-run exit/cleanup. These collectors are
implemented in source; no twenty-run collector campaign has yet been executed for
this candidate. Current signed-release campaigns on the reference host, production
remote attachment samples and RTT qualification remain outstanding. The native CI
workflow likewise does not claim reference-host latency qualification. See
[the measurement boundary](mochi_bundle.md#diagnostic-latency-samples).

## Ownership and protocol decisions

- `iroha_deploy` owns environment/context state, genesis/config rendering, local
  supervision and dataspace provisioning. Move the useful Kagami and Mochi
  implementations into this owner; it must not depend on either frontend.
- `iroha_managed_ipc` owns the owner-authenticated local transport and the handoff of bound
  listeners. A validator adopts its sockets through it and links no deployment or wallet crate.
  The worker starts the four validators under the original deadline. As each child requests
  adoption, the worker matches its native process ID to its seat and transfers that seat’s sockets.
- Musubi exposes the canonical typed compiler/deployment adapter. It accepts an
  immutable SDK configuration and alias scope, and calls `iroha_contract_deploy`.
  It does not depend on the environment engine.
- The supervisor owns live process handles and one environment lock. Frontends
  attach using owner-authenticated Unix sockets or Windows named pipes. They do
  not signal processes identified only by stored numeric PIDs.
  Terminal cleanup cancels new work and joins activation, maintenance and attachment
  tasks before publishing completion or releasing that lock. Authenticated `down`
  uses one observation deadline across IPC and ownership release; a timeout never
  proves cleanup. Cancellation preserves signed operations and ambiguous submission
  markers for exact read-only recovery without authorizing another paid dispatch.
- Managed generations and exact operation journals survive `down`; `reset` is
  explicit and local-only. Project context selection lives outside the project.
- Native dataspace instances have independent World/State, queues, Kura, body and
  artifact stores, events, archives and safety records. IVM ABI V1, canonical
  Norito, exact quorums and signed RS16 availability remain mandatory.
- All private peer and Torii traffic stays on loopback. Parent traffic contains
  public registration and certified root proofs only. No private relay fallback
  or global replay of private bodies is allowed.
- Artifact instructions, storage, routing, queries and receipts carry explicit
  dataspace scope. There is no hash-only global fallback for private artifacts.
- Initial network discovery uses the installed HTTPS origin, expected chain and
  address prefix. Signed genesis and certified epoch transitions authenticate parent
  state. Retained network identity and verified progress cannot be replaced or rewound
  by later responses. Setup reports certified registration, not fresh quorum readiness.
- Self-service admission grants only the governed dataspace capabilities. Exact
  rent, fees and original validator staking custody are required. Automatic
  budgets use dedicated managed test wallets and verified faucet allowances.
- Private finality and parent anchoring are distinct facts. Receipts report both;
  an anchoring timeout cannot undo already finalized private execution.
- Distributed private hosting, general cross-dataspace contract calls/AMX,
  Minamoto mutation and hardware-backed offline monetary guarantees are outside
  this developer workflow.

The publication clock and replay journal use the shared native filesystem owner on Unix and
Windows, with explicit initialization, existing-only reopen, original lock/file snapshots and
bounded recovery of unpublished atomic staging. The signed transaction writer is shared by model
and wallet callers. Purpose-specific wallet APIs can retain the exact unsigned request before a
managed attempt is committed; quotation and signing resume that original request. Managed
bootstrap retains clock-independent policy and fee intent. Only a newly started worker can issue
a finite, cancellable authorization for unfinished initial work. Expired unsigned requests may
advance through a bounded retained attempt chain; quoted payloads, signatures and paid carriers
are never replaced. Complete local recovery creates no authorization, and missing parent custody
with retained child work refuses without recreating history. Combined native validation remains open.

Seed storage uses the same portable filesystem owner. Provisioning explicitly initializes the
original owner marker; ordinary startup refuses
missing ownership. Canonical CAR records publish without replacement as immutable private files;
interrupted pending writes remain visible tombstones. The daemon storage modules and their
existing finality/custody fixtures use the portable owner. Native whole-service and Windows
execution are still qualification gates.

Authenticated provider-inventory reads retain the daemon's original live inventory and recheck
native archive, order, completion authority and admission before and after reading. The publisher
uses its own ordinary SDK identity to acquire complete original signed attestations from at least
three independently selected provider origins before constructing registration payloads. Its
immutable checkpoint binds every original attestation and the complete canonical storage request;
recovery never substitutes compact references or refetches missing anchored originals. The native
paid pin coordinator retains original requests, fee authorization, signatures and ordinary Queue
submission. The concrete storage backend stages exact finalized seed bytes through the existing
publisher-source owner and reports completion only from actual native provider workers. Generated
TLS selection binds the original network, provider, certificate and dedicated listener port.
Stock startup now selects the complete configured publication installation, opens its original
journal/seed/clock/pin custody before binding the private listener, and uses fresh native discovery
for each of the original three providers. The generated runtime installs this configuration only
on the seed peer after aggregate activation. These source paths require combined native validation.

## Qualification and documentation

Installed-runtime fixtures exercise both the local four-validator workflow and a
disposable four-parent/four-private attachment. They check all three contract inputs,
exact repeat receipts, localnet restart recovery, funded parent provisioning, paid SNS
ownership, private execution and independently authenticated parent anchoring.
The installed macOS attachment check verifies a four-validator private root
against its four-validator parent and confirms shutdown of both and the ingress.
Restricted transaction gossip selects the independently signed private
root's authenticated next-height committee; it does not require a parent lane record.
The local workflow covers retained restart and fresh reset without releasing reserved
ports during startup. Mochi’s headless walkthrough exercises genuine quickstart,
quoted account funding, contract deployment, mutable calls, views and all state
listings, followed by verified zero-peer shutdown.
A native macOS ARM64 window walkthrough also verifies Quickstart, fee-reviewed source
deployment, initialization and mutable calls, views, saved-journal recovery, retained
state after Stop/Start, all five state collections and zero-peer shutdown. Its Taira
attempt reports the current discovery failure and restores the original local selection.
The interactive loopback fixture compares the Network ID on the Endpoints page and
the Home attachment receipt with the signed parent registration. The initial listener
handoff timed out. Retrying the retained child from the window completed attachment.
Stop showed zero of four validators, and teardown confirmed all 20 listeners closed.
The CLI attachment fixture also checks that its private canary, complete artifact bytes and listener token are absent
from captured parent requests and retained parent files. This bounded regression
leaves universal secrecy, official Taira readiness, signed multi-platform release
qualification and the DX7 latency targets open.

Signed genesis context now selects a global or private dataspace root. A private root binds
the exact parent network and full 64-bit dataspace identifier; its own genesis and chain label
derive a native Dataspace instance with root index zero. There is no node-local scope toggle
or missing-field fallback. Routing, execution-time instruction authorization, artifact
scope and parent registration are exercised together by the disposable attachment
fixture. Its bounded privacy checks do not establish universal secrecy or official
Taira readiness.

Immutable artifacts use `ContractArtifactId { dataspace_id, code_hash }` throughout
storage, native instructions, queries and access hints. Equal bytecode hashes in
different dataspaces do not share uploads, manifests or read authority. REST artifact
resources include both identifiers and return their exact network binding; there is
no hash-only lookup fallback. Private roots require an owner-held listener API token
on every Torii route, including otherwise public gateway resources. Generated private
node and client contexts retain that credential automatically, while account signatures
and revocable ledger permissions still authorize individual reads. These source
boundaries remain subject to the combined private-network qualification above.

Global and private genesis commit one `RootFeePolicy` under `root_fees_v1`.
Private roots select
an exact dataspace-restricted currency and decimal transaction rates with positive
base and gas charges. Private execution derives its fee schedule from that committed
policy and burns the payer's exact private balance. Node-local currency/rate settings
cannot replace it. The global XOR economy remains separate. New governed private
roots reserve fee custody at genesis. Activating the [private sponsor program
owner](nexus_fee_model.md#independent-private-data-spaces) requires a child
administrator certificate and validator support. Genesis recipes author the
policy directly. Node configuration accepts no monetary override. Both signed policy digests are still checked at startup. Runtime startup,
committed policy changes and paid private execution require combined qualification.

The parent now retains a canonical `PrivateDataspaceRegistry` and native
`RegisterPrivateDataspace` / `AnchorPrivateDataspace` transitions. Registration
requires a committed global root, an active SNS dataspace lease, its exact owner
and ownership generation, the parent's genesis identity, and the chain-governed
`private_dataspace_admission_v1` quota policy. Missing policy disables new
registrations. An external child cannot claim an existing physical parent
dataspace or lane; later physical catalog/lane policies cannot claim a registered
child either. Exact registration retries retain an advanced cursor. Lease expiry,
suspension or ownership replacement stops further anchoring without resetting the
child's registered genesis or committee.

Compact anchors retain the exact permissioned four-validator child context and
accept only contiguous genuine three-vote CommitQCs. Child genesis bodies,
transactions and artifacts never enter these records. Parent ordinary-write
receipts bind the public record to an exact certified execution result; a client
must verify them against independently authenticated parent finality. The bounded
`/v1/private-dataspaces/{dataspace_id}/records/{height}/proof` route and SDK reader
use the original certified archive write, never current mutable state. These model
and executor boundaries still need their complete runtime, funding,
crash/restart and privacy qualification before the remote command is declared ready.

`iroha_deploy::bootstrap` discovers the selected network through its installed HTTPS
origin and verifies signed genesis, certified epoch transitions and the recent native
checkpoint. It does not require an additional release signer or checkpoint publication.
Exclusive private custody retains the exact profile, network identity, faucet terms
and monotonic verified progress. A changed network requires a new context. The native
World schema is fixed by the compiled reader, not supplied by a response.
`ParentFinalityStore` retains certified progress and publishes before exposing it.
Ordinary setup verifies certified parent state and exact transaction receipts. This
is distinct from fresh quorum observation, which remains mandatory for explicit
readiness and custody operations. Uncertain publication requires reopening custody;
missing records never silently become a fresh trust decision.
Initial bootstrap, finality, provisioning and attachment directories publish their complete
records and lock files atomically. Native wallet preparation first publishes its exact
unsigned request with the lock, then retains the quoted payload before signing and the
signed operation before dispatch. A crash can expose one of these complete durable
stages, but cannot expose a lock-only operation at its final path. Read-only recovery
never finishes preparation; explicit preparation preserves the original request, payload,
nonce, quote and lifetime. Retiring a clean request-only stage grants no replacement
authorization. The generated parent's live capability authorizes any permitted unsigned successor;
status, recovery, maintenance and daemon restart cannot create that capability. Cancellation is
checked at the wallet's preparation, signing and submission boundaries, including after HTTP
preflight. Native interruption and whole-worker qualification remain required.
A generated first reserve policy or provider Configure may carry its actual fresh native
absence proof through its own successful Original publication into the first unsigned
reservation. The sole transition requires an inactive decoder, the same native operation
owner and exact Original bytes, and a genuinely empty history before its own ordinal-one
reservation. Existing intents, recovery, replacement and enrollment keep independent native
acquisition. The receipt grants only unsigned request retention; fresh finality and current
native prerequisites are still acquired after wallet inspection before payload preparation.
An outage or state change between initial selection and unsigned retention may therefore
leave a recoverable unsigned request, but cannot authorize signing or dispatch. The eligible
path no longer probes the same immutable original evidence endpoint a second time. Profile,
source, authorization, wallet, fee and finite-clock fences remain independent; no receipt
survives the call or replaces current signing authority.
Each managed operation stores its dispatch, closure and attempt metadata in one bounded
canonical Norito `operation.nrt` image. Logical component frames retain their 16 KiB limits
and staged semantic decode order. The image has its own finite aggregate-frame bound,
intersects inherited decoder limits, and retains the 64-row and cumulative attempt bounds.
Pending Original bytes retain their existing purpose-specific bound.
Updates compare the exact previous image and read back the durable replacement under the
existing purpose lock. Native attempt and wallet transaction directories retain their own
identity, inventory, permissions and current-authority checks.
A new fixed operation directory atomically publishes its explicit unselected metadata state.
Initial publication durably retains the exact pending Original bytes before creating
`original.nrt`, then promotes the metadata to its published-Original state. Explicit producer
recovery completes only that pending publication before selecting fresh inputs; read-only
operations cannot complete it. An existing operation directory with missing metadata or
a lost published Original refuses recovery. This does not detect deletion of the entire child
directory without a retained parent commitment.
Enrollment reservation and its initial metadata image publish together. Operation inventories
reject the retired scattered metadata files; there is no fallback or migration path. Native
crash, corruption, resource-bound and unchanged latency acceptance remain required for this layout.
Managed environments likewise publish keys, signed genesis, final-path configurations
and their sole generation manifest together. Only an unpublished stage may be discarded
under exclusive operation ownership. A published incomplete generation fails closed;
retrying cannot silently replace its identity.
The original foreground attachment deadline is published with the exact generation
binding before a supervisor can start parent work. Automatic startup must not select
the shorter background relay budget while that foreground activation is being written.
Expired or rejected parent transactions remain bound to their original journals and
are reported as terminal failures; retry cannot renew their signed lifetime.

The shared deployment report captures the original execution network and root scope
before dispatch. It preserves the canonical receipt and journal, and binds any separate
historical parent observation to the original child and parent networks. Changed local
selection or an unavailable parent observation cannot overturn that original Applied
result. Transaction-status scope on a private root does not imply public-parent inclusion.

The release requires an original committed global root and also binds the native
World schema, account-address profile, BLS member endpoint hints and
an optional exact faucet authority/currency/allowance with finite fee and namespace
rent caps. Hints never grant committee membership. Native public checkpoint reads
use the independently installed HTTPS location, one absolute deadline, a finite
response bound and no wallet credentials or redirects. The installation artifact
has exact named profiles; a missing Taira profile cannot select a response-supplied
key. Automatic parent SDK contexts use only the signed endpoint mapping and reject
child listener credentials. Optional build-registry roots explicitly select parent
discovery; a cold fetch authenticates the current provider policy and native token
signer against a newly observed parent decision. A private child context cannot
select its own registry or forward its listener credentials.

After consensus and the transaction gossiper start, managed validators receive transaction gossip
through their bounded low-priority relay. This lets peers include the original signed gateway
qualification Check while Torii is still starting. The relay keeps its per-peer ingress limits
and its single low-priority queue through startup. Other messages enter normal service at the
Torii handoff. Standalone daemons open all relay classes at the usual Torii handoff. Emergency Fast retains its bounded peer and trust subscription after that handoff.

The daemon reports the native gateway qualification or initial pending-reconciliation phase on a
startup refusal. Its provider-ingest archive startup report names the missing and observed heights
for an authenticated coverage gap and keeps private filesystem and codec errors opaque.

The composed cold-package workflow remains unqualified. Initial funding, governed token
custody, signed compliance catalog installation and runtime activation are wired into the
startup worker. Bounded advert/catalog maintenance rechecks current native discovery before
replacing its finite readiness observation. The worker services the longest-overdue provider
on either clock first. A failed turn delays only the attempted provider. All three original
expiries still bound every turn. After the three catalog and advertisement publications,
startup verifies the three provider discoveries and custody records against one freshly
authenticated Global decision. One cursor owns finality. In each unmetered read round,
the cursor validates the common network profile and the three providers open their original
custody locks and bind the original signer policy, owner and schema before it selects the
block. A local refusal ends the round before the quorum read. Each provider revalidates
its complete original profile and operation lock after block selection and before its GET.
Each provider's authenticated discovery response also carries its original World, owner and
custody record. The custody owner verifies those bytes against its independently selected
signer binding, native schema and certified block, then checks the retained enrollment.
Only a complete set of three rows at one decision can refresh readiness. A repeated
decision consumes one of the four cut acquisitions. At the same decision or a newer height, all three rows are read again. A height regression
or a different decision at the same height ends the attempt. The locks are released within that round.
A shared renderer supplies the immutable input for opening that cursor, Bootstrap
and the existing promoted catalog journals. Each purpose reacquires its own physical lock and
revalidates the source. Concurrent read-only verifiers join before the aggregate accepts any row.
The common UTC and monotonic clocks start before the first proof. An active decode owner
keeps the independent serial proof operations and requires the same certified decision across
all three. Each bounded maintenance turn allows only the chosen provider to publish
an advertisement or advance a catalog. It then checks every provider's exact promoted catalog,
owns one fresh Global cut for all three independent signer/custody reads, and revalidates the
owned launch. The old aggregate remains authoritative until every check has returned and all
old UTC and monotonic bounds still hold. When publication succeeds before a later proof fails,
the next turn can recover that provider’s signed, acknowledged and currently serving descendant
from its original catalog chain. For a shared renderer, the three status GETs join between fresh
original child, renderer, plan and private-catalog checks. Each gateway independently verifies its
original chain, acknowledgement, endpoint, status and exclusive validity. At each of the four
catalog checks, the renderer compares the three plans in provider order within one read of
its immutable image. Each slot retains its own bounded decode and four operation-lock
observations. A full image check opens and closes the read, even on an ordinary refusal.
No image read spans a status GET. Each launch check also reopens the three independent
provider directories, joins their component and receipt checks in slot order and reads
each of the four original and launch file pairs in its own directory scope. Every file
retains its private leaf checks and digest comparison. Changes restored entirely between
the entry and exit checks of a scope may go unseen. The subsequent native read selects
each provider's enrolled custody from the same authenticated original revision.
Owned profiles and active decoder limits keep the independent per-provider reads. The selected writer keeps its previous
anchor throughout the turn and checks any new promotion receipt against the independently
authenticated head.
Catalog recovery alone grants no readiness. A read-only refresh of another provider preserves
that provider's place if its signed publication is due. Restart reconstructs each provider's native-selected
enrollment and exact independent ancestry. Retained aggregate references can require original
component material but cannot select native state or replace missing committed bodies. Automatic
custody renewal withdraws Ready before a finite bounded turn, then reuses the original paid
readiness receipt across an owned restart. All three providers must remain current; unchanged
providers keep their original monotonic enrollment timers across another provider's renewal.
Startup continuation and aggregate construction select immutable provider plans through the
retained renderer, with fresh whole-profile and operation-lock checks at each selection.
Current enrollment, discovery, live gateway validation and observation clocks remain independent.
The generated bootstrap wallet caps the SDK's automatic transaction-status polling
interval at 50 ms. Torii can still request a longer delay with `Retry-After`.
Cancellation guards dispatch. The same absolute deadline, signed journal and
independent reconciliation still apply.
Ordinary wallet submissions and paid renewal use the standard SDK cadence.
Before discovery, a shared renderer may return the three original plans from one
launch validation round. Full material checks bracket the round and every child is
checked again on exit, including on ordinary refusal. No validation result crosses a
network request. Changes restored entirely between observations can go unseen.
Each renewal turn can borrow the same renderer's immutable inputs. It must reopen
the existing Bootstrap lock and reread the selected policy before opening provider
custody. An unavailable original fails the turn. Owned profiles and active decode
limits retain standalone reads and independent per-provider validation.

Cold restart after an active storage launch remains open. In a four-validator restart, the
Catalog launch committed H33 and H34 with provider ingest disabled. Each provider archive
ended at H32. The next StreamTokens launch correctly refused the missing H33. The warm
restart carries its paid receipt, native transaction carriers and validated revision in
memory. A cold worker must independently authenticate the selected enrollments and their
revocation and expiry before using a retained revision. Deploy and SoraFS own the choice of
that cold-start proof or a design that continuously captures certified heights while retaining
the exact sealed outbox and its admission pins. The [storage contract](sorafs/sorafs_node_storage.md)
defines the archive's zero-gap startup check.

Active decode owners and independently owned profiles keep standalone capture. Ordinary refresh
also keeps its standalone capture after releasing its gateway owner.
Each runtime selection uses a bounded checkpoint-import scope across its three temporary custody
readers. When the three readers join under one shared renderer, each initial interval inspector
borrows that exact immutable profile for its entry and exit comparisons. The inspector reopens
its child lock and checks the provider slot at both boundaries, including successful observations
of an absent or pending dispatch. A pair of lock opens around only immutable shared image and
slot comparisons shares one private directory scope. Ancestry is checked at entry and on every
ordinary exit. Both opens check the original file identity. A directory change restored wholly
between those ancestry checks may go unseen. Full profile reads keep separate directory scopes
before and after each read. To select policy, the shared reader opens each provider role file
afresh under its original private directory. It checks the directory ancestry before and after
the read and again after decoding. The Ed25519 key must still match the role account. Signing,
owned profiles and callers with active decode limits retain their independent reads.
The body parser still validates the full profile independently on entry and exit. The renderer checks the complete image before
opening the children and after joining them, including on ordinary refusal. A change restored
entirely between observations can go unseen. Serial inspections keep their independent checks.
An owned peer start or one bounded refresh of the same renderer can lend its import scope to
successive launch checks. A callback-free startup round also shares one such scope between
its two complete material checks. It releases that scope before any retry or subsequent operation.
The supervisor records elapsed worker times from bootstrap through catalog promotion.
These markers describe startup progress and confer no readiness.
Only pure epoch validation and exact imports keyed by network, chain
and complete checkpoint bytes can be shared. Each check reads the source and wallet again,
reopens native locks and checks the live revision and original intervals. The selected writer
and native discovery remain independent. The refresh releases its scope before final provider
selection, and no attempt, retry or returned observation inherits it.
Checkpoint export and canonical encoding bounds checks each share exact immutable epoch work
within that one producer call. Export still verifies the fresh witness, certificate and retained
decisions; encoding still checks every bound. The workspace ends before return or serialization,
and active decode owners retain their original independent validation and allocation charges.
Current attestation validation also shares pure epoch work across its ordered genesis and tip
proof checks within one call. Both proofs, certificates and runtime bindings remain mandatory;
active decode owners retain both independent decodes and their original charges and refusals.
Catalog startup retains each native-selected predecessor component before renewal and reconciles
an already-applied original renewal before strict current-use rendering. Initial startup and
purpose-closed renewal authorization share one finite epoch/claim owner. A later owned turn may
retire an expired, canonically proven unsigned wallet request while preserving its still-valid
attester body and original fees. If that body has expired, the sole custody body history can
retain a successor before attester signing, using fresh native predecessor evidence and live
purpose-closed authorization. The history permits at most 64 bodies and 64 aggregate dispatch
reservations. Paid payloads and signed envelopes remain immutable and retain exact recovery.
For inactive decode contexts, the read-only renewal parser with at least three original bodies
retains one bounded epoch source through complete entry and exit checks. Each selected epoch
and optional claim is freshly read before use; unselected changes may refuse at exit after
later wallet inspections. Changes restored entirely between observations need not be observed.
Within the same inactive read, signed Original comparisons borrow the exact owner’s freshly
authenticated provider plan. A full original-profile check closes every ordinary result, including
early errors; a persistent profile change supersedes a parse error. A change restored entirely
between entry and exit may be unobserved. The borrow ends before wallet callbacks, and each
callback keeps its own checks. No source or authorization verdict escapes the parser. Active
budgets preserve the original physical validation recipe; signing, retirement and publication
retain independent complete checks. The same inactive parse reuses a signed Original’s canonical
length and digest from its freshly decoded record snapshot; later history verification uses
that immutable Original's already established digest. Before that iteration's wallet callbacks,
scope and epoch-reference construction reuse the exact selection and reservation hashes already
produced for its successor. Each use rechecks active admission; absent successors and active
budgets retain the original hash computations. All native rereads, source exits and wallet
callbacks remain mandatory. The original deep-history latency gate remains outstanding.
One Finish invocation now owns a lazy immutable wallet account and at most 64 heap-backed
terminal-record readers across its canonical reparses. Each callback reacquires the native
journal lock, reads the complete inventory and exact record bytes, and constructs and compares
the caller's expected Plan and fees. Only unchanged retired Request/Retirement images and their
pure retained Plan timestamp can avoid repeated decoding and signature checks. These values
carry no live authorization, source-currentness or deadline verdict. A changed record or any
inspection/reparse error clears the readers; the workspace ends before Finish returns. Standalone
reads and inherited or late active decoders preserve their original validation recipe. The
unchanged 64-body expiry test still requires successful native qualification.
Eligible terminal wallet reads also share one closed journal inventory/read ancestry scope;
fresh inventory, original-lock, leaf and decoder checks remain in their original order.
The scope closes before purpose and expected Plan/fee comparisons, including on ordinary errors.
After an exact successful local body publication, the inactive body owner consumes a private
write receipt into a freshly admitted head. Receipts come only from the original native
anchor, reservation, retirement, activation and signed-Original writers and their exact readback;
they cannot be loaded from a path, reconstructed from a digest or used for signing or dispatch.
This path preserves held immutable selection/body values after fresh byte, identity, permission
and complete namespace checks, avoiding another cold checkpoint/signature reconstruction of
that already authenticated prefix. A newly supplied mutable head and complete snapshot chain
replace the previous scope; no historical active flag or snapshot-pass coverage is carried forward.
Only an already closed History may share its immutable parsed record owner into that new scope.
An inactive same-owner handoff performs one final full operation/attempt handle census after
its infallible record/scope clones; the original three adjacent censuses share the exact
retained handles and cross no callback, source read, decoding or effect. The final census
retains its complete native entry/exit bracket. A persistent native
refusal still closes before the handoff returns; a change restored entirely within an omitted
earlier census may be unseen. Active budgets retain all three censuses.
The existing fresh current-body census still runs before its first wallet callback, and every
canonical wallet inspection, callback closure, native-effect absence, selected epoch/claim read
and full parser exit remains. Ordinary epoch-reference errors also close current source custody
before returning. These are ownership handoffs after successful writes, not retained freshness
or authorization verdicts. They remove recovery-only reconstruction/parse observations, including
those parsers' redundant native record acquisitions; a source mutation restored wholly within
those removed observations may be unobserved. The remaining original-source checks protect every
real effect and successful return, and immutable-prefix source substitution refuses even when
its new bytes would independently form a valid cold image. Simultaneous failures keep the existing
profile, snapshot, retained-owner, epoch and current-source precedence. A failed or uncertain
write yields no receipt; startup, external mutations, ineligible parsed-record owners, and active decode
budgets use the canonical recovery parser. Existing 64-body/dispatch, cumulative byte, descriptor,
stack and finite authorization bounds remain; this change supplies no latency qualification.
The native unsigned-closure transition now uses sealed read phases whose only inspector
reopens and authenticates existing wallet journals; account construction and effects remain outside.
Each phase borrows only its exact immutable snapshot and closes the complete predecessor/current
graph, original native handles and enclosing snapshot on every ordinary result before publication,
retirement or a returned receipt. Successful inactive phases retain both predecessor entry
directions, both current-head exit checks and the complete reverse predecessor exit; only the
duplicate forward predecessor exit is omitted. Exact retained scope ownership binds the prefix.
Any optimized exit error performs the original full exit before returning, and failed reads or
active decoders use the original sequence. Both native wallet inspections and current-body
callback checks remain fresh. Only an exact completed predecessor receipt and a consumed current-read token can
share adjacent pure binding and wallet-entry checks. Persistent older-sibling failures close the
phase, while a sibling changed and restored wholly between its observations may be unobserved.
No phase conveys an atomic snapshot, currentness or signing authority. Generic inspectors, foreign
owners and inherited or late active decode budgets retain the original validation recipe.
The sealed reserved successor and its target are the same immutable owner. An inactive
successor-binding check performs their adjacent duplicate validation once, at the final
original position before binding comparisons or wallet access. Its full native source scan
and entry/exit custody remain; no source verdict crosses a callback or effect. Inherited or
late active decode owners retain both observations. A source change restored entirely within
the omitted earlier observation may be unseen.
Adjacent current-body and active-enrollment checks at reservation, publication and root
retention share one exact immutable snapshot read phase. A fresh current-body local census
precedes the original active-scope checks; a complete forward and reverse mutable graph
closes every ordinary outcome before the original snapshot exit and any subsequent write.
Persistent graph failures override ordinary inner errors. The first predecessor observation
moves to the final graph, so a change restored wholly inside the phase may be unobserved.
Unmatched owners, bodies without a predecessor and inherited or late active decode budgets
retain the original sequence; closure-only publication retains its current-body-only check.
The unchanged ten-second body and 64-body campaign gates still require native qualification.
The concrete generated enrollment worker likewise groups only its empty current-body read
prefix. Its three original wallet-verification entries cannot call a wallet while the body
has no attempt, and both canonical rereads remain. Exact predecessor and immutable snapshot
coverage ends before reservation, claim, retirement or any callback. A reread discovering an
attempt closes all source custody and resumes the original algorithm at that same wallet entry;
it does not restart or replay an earlier transition. Existing attempts, fixed bodies, first
bodies without a predecessor, generic workers and inherited decode budgets keep their original
sequence. A late active decoder cannot borrow predecessor coverage. Persistent source failure
wins an ordinary phase error; a sibling changed and restored wholly between observations may
be unobserved. The live origin, authorization checks, term selection and effects retain their
original positions. This structural reduction does not establish the unchanged latency gates.
An inactive, exact snapshot-owned local history census uses one closed operation reader for
its entry and exit checks. Parser-local reads borrow the original root reader and tree from
one canonical root boundary; each full-graph direction borrows its caller's existing tree and
root reader without changing graph order or the enclosing source checks. Every inventory,
Original hash and metadata read remains in order. Exact fresh metadata bytes may reuse decoded
immutable terminal fields; mutable heads and active decode budgets still decode. Handle-only
retained censuses likewise bracket each original operation once while visiting every descendant
owner. Each operation reader closes before the common root/tree exit and before any wallet
callback or write. Explicit generic tree reads of the anchor still perform independent
full custody checks; only the owning root boundary lends its original reader. A persistent
operation custody failure can supersede an ordinary inner error; a change restored entirely
inside a scope may be unobserved. Active or newly inherited decode budgets, unmatched owners and
reads without a tree retain their original scope sequence. Full graph checks remain independent
of wallet or write operations; no native freshness result survives the census.
Within that admitted census, the two attempts-root inventories share a borrowed root reader.
Each attempt keeps its own native suffix scope; reserved empty tails keep their original
open, inventory and revalidation sequence. The root closes before operation metadata exit.
For the exact immutable snapshot layout, the root inventory and its adjacent Original and
anchor reads share one native scope. The external selection reference remains independently
checked, and the enclosing tree still closes on every ordinary result. Active budgets and
custom layouts keep their independent root checks; root changes restored entirely inside
the combined scope may be unobserved.
After those base and external-reference checks, the bodies-container inventory and ordered
activation/unused records share one container scope under the same enrollment tree anchor.
Every body retains its own suffix checks and Reserved metadata reads. The container closes
on every ordinary result before the tree exit; persistent custody failure overrides an inner
error. Active or late decoders and custom layouts retain their independent scopes.
Within the complete read-only graph traversal, a separate borrowed capability covers only an
exact body's immutable Original already checked by the enclosing snapshot entry and exit.
Persistent source failure at exit supersedes any ordinary inner result; a change restored
entirely between observations may be unseen. Parser-local and wallet callback checks retain
their fresh Original reads, as do active budgets, unmatched snapshots and standalone bodies.
Scope evidence can share native ancestry within the complete graph traversal or an already-owned,
callback-free parser-local census. The parser-local census keeps both fresh Original reads;
it does not borrow graph-only Original coverage. Root inventory and body suffix checks remain
fresh, with complete root and immutable snapshot checks at both outer boundaries. Exact snapshot
and native handle ownership determine prefix sharing; reopening the same path does not qualify.
All identity, semantic, predecessor and fee comparisons remain independent. Persistent source
failures still supersede ordinary inner results; a prefix change restored between observations
can be unseen. Active budgets, missing or foreign snapshot owners and unmatched native prefixes
retain their independent ancestry checks.
Completing an already-reserved successor that expired during downtime consumes that turn's one
replacement claim; attempting another body in the same turn returns `ReplacementLimit`. A later
fresh invocation may advance that unused body. Missing anchored local material refuses without
reconstruction.
Generic observation failures still use bounded retries because the existing source/SDK errors
conflate transport and proof rejection. Native qualification of this composed unsigned-body
recovery remains pending, alongside renewal and interrupted-bootstrap authorization qualification,
qualification of the implemented native paid pin coordinator and publisher acquisition of original
signed attestations, and the implemented stock publication-service and generated runtime projection.
The explicit generated publication API accepts the original client image, namespace binding and
owner-paid fee intent, exact prepared three-provider transport, and generation-bound journal/cache
paths. First use advances the original anchored wallet namespace parent; resume and recovery
retain the original request and cannot authorize another namespace transaction. Kagami
`package publish` and the Mochi Packages view call this same API and display its canonical
result, diagnostic and exit status. Resume uses the original operation without reopening source
files. Managed contract builds use the original generation build cache, separate from publication
cache; local source, bytecode and local-only packages perform no cache I/O. The implemented
frontend handoff and three-provider cold publication still require qualification, together with
DNS timeout/rebinding and revocation coverage, and the complete
HTTP/TLS, JSON, CAR and cache 64 MiB peak-RSS gate. Local-package smoke and isolated transport or allocation tests do not
establish that combined result.
Native provider ingest now carries a mandatory governed completion signer independently
of the provider owner throughout Model/Core, storage runtime and SDK consumers. Owner-only
authority CAS and provider-scoped completion permission remain native checks. The generated
profile funds the dedicated signer and the startup worker provisions its authority through
the sole wallet before activation. Qualification still requires a real distinct-key
Set-to-Complete flow, once-only recovery, current native token/chunk serving and native
Windows custody; direct storage injection or a relaxed key check cannot close it.
An explicitly empty external compliance-feed inventory is valid, but still requires the normal
signed catalog, independent acknowledgement quorum, promotion and freshness checks. Its production
feed transport refuses every unconfigured host before DNS or HTTP; it does not bypass compliance.
Its harness must exercise the native gateway owner with atomic quotas, leases and
durable callbacks through the complete daemon service graph. The SDK's bounded
provider-discovery reader authenticates current token custody against an independently selected signer
binding and certified native State, including configured-but-unenrolled controls.
That evidence supplies enrollment inputs; current signer eligibility and download
admission still require their separate checks.
New local provider profiles advertise the issuer's default 900-second account-read lifetime.
Paid issuance and gateway readback consume the same signed interval. The gateway also
enforces the shorter of the original token expiry and its governed serving lease.
The first release removes external broker gateway authority; bare gateway DTOs and
test providers cannot supply the native deployment authority.

The wallet owns a closed initial reserve-policy operation: revision one without a
predecessor, exact asset and role bindings, and original signed fee/deadline terms.
Its journal permits once-only dispatch and read-only recovery of that same request.
Caller-selected fields do not prove policy absence or governance permission.
The independent reserve-policy reader binds the selected Global decision and native
schema to the manager's direct governance permission, selected account and asset keys,
and exact policy and activation provenance. Its account-authenticated Torii route
works before service activation and shares the native snapshot and bounded transport
owners. Authenticated singleton absence does not establish namespace emptiness or
initial activation eligibility. The managed initial-policy coordinator authenticates
the original generated roles and signed genesis, retains the original policy and
authorization, and delegates signing and once-only dispatch to that wallet owner.
Native Set execution checks activation eligibility. The coordinator reports activation
only after independently verifying successful inclusion of the exact original
transaction and a fresh policy proof matching its policy, manager and activation time.
Read-only recovery never prepares or dispatches a transaction; historical inclusion
remains reportable when current evidence is unavailable. Current-candidate native
validation of managed collateral/credit/capacity provisioning and durable service
activation remains required for unattended cold-package setup.

The wallet also retains a closed provider reserve-registration request with its exact
selected policy, provider owner, underwriting terms, fee authorization and UTC deadline.
Its single native registration instruction uses the existing once-only journal; recovery
preserves the original signed wire. Native execution owns policy, operations-authority,
provider-owner and partition-absence checks. The managed registration coordinator uses the
original shared reserve-operations credential and retains the manager's finality context;
TopUp and capacity transactions use the selected provider's owner credential.
Its independent native account proof authenticates the exact provider owner, active policy
and optional partition at one certified Global cut through an account-authenticated route
available before service activation. The coordinator retains immutable selection and
authorization, delegates once-only dispatch to the wallet, and keeps historical successful
registration separate from fresh provider facts across restart, policy rotation and outages.
Read-only recovery never prepares or sends a transaction. Registration creates an unfunded
`Warning` partition. Current-candidate runtime validation, funded collateral, credit,
admission, capacity and durable configuration publication remain required before managed
service activation; neither registration nor its proof establishes usable collateral backing.

The managed top-up request retains the generated provider's selected policy, complete
partition, revision, movement id/amount and original UTC/fee authorization. It shares the
registration proof reader and the wallet's once-only journal. Preparation and first dispatch
require a fresh matching predecessor. Historical request evidence has a private constructor:
it requires the exact signed native TopUp request in an independently certified successful
carrier. Public transaction reports cannot create that evidence. Recovery preserves it across
current-read outages; an unprepared expired intent performs no reads, quotes or dispatch.
Current provider facts remain separate. Request execution grants no approval, transfers no
principal and establishes no service readiness.

The managed approval owner requires that original opaque request evidence on every call.
Its journal retains request claims for equality checks; decoding them cannot create historical
authority. It selects a fresh complete provider partition, current revision and active policy,
including legitimate policy rotation after the request. The wallet retains the exact manager
decision, rationale, UTC deadline and fee authorization and permits once-only dispatch.
Native execution resolves the Pending movement and atomically transfers provider principal
to custody. Historical approval requires the exact successful signed decision carrier joined
to the original request evidence. It remains separate from current account facts across
outages and restart; expired unprepared recovery performs no reads or signing. Native
component controls cover rotation, stale rejection, transfer, fees and recovery, but remain
unexecuted on the current candidate. The combined funded collateral, admission, capacity
and durable service activation path remains unqualified.

Provider credit updates require an explicit predecessor: `None` requires native absence,
and `Some` binds the canonical hash of the complete current record. Execution compares it
before reserve scans or mutation and retains the existing backing and slash checks. The
wallet preserves that selection, the full desired record and original fee/UTC terms through
once-only dispatch and recovery. The account proof authenticates optional credit alongside
the policy, owner and partition at the same certified Global cut; it conveys current facts
without granting service eligibility. The managed initial-credit coordinator retains the
generated roles, complete intent and original checkpoint, checks fresh absence before
preparation or first dispatch, and always submits the native absence guard. A collision
cannot become a replacement update. Recovery preserves the original successful carrier
and withholds any current cut older than it; expired unprepared intents perform no HTTP.
Native runtime validation remains open. Native capture preserves the nominal codec
identities and updates the populated guarded-instruction frames from their compiled owner.

The wallet's capacity-declaration operation retains the complete canonical manifest,
selected policy/partition/credit claims and original UTC/fee authorization. It signs one
provider-owner `RegisterCapacityDeclaration`, preserving native replacement semantics;
preflight observations do not become a capacity CAS. Recovery retains the original
envelope, and stake declarations transfer no principal. The managed capacity owner selects
the original generated plan and derives principal and nominal credit from canonical pricing
and reserve underwriting. It retains complete original inputs before the wallet operation
and keeps exact historical completion separate from fresh current facts. The startup worker
now composes automatic funding and initial service activation with explicit finite authorization
recovery; combined native validation remains open.

The same account proof also authenticates the provider's optional complete capacity
record and the required governed pricing cell at its selected Global cut. Capacity
may be absent, future or expired; these facts grant no registration or service
eligibility. Economic consumers validate the authenticated schedule before using it.
The native publisher retains all three typed credit/capacity/pricing frames and
their allocation reservations through response encoding. Combined native runtime
validation remains required.

The optional native Torii HTTPS listener shares the public router, authorization,
connection limits and shutdown with HTTP. It loads bounded private DER material and
limits TLS handshake time. Endpoint admission names this server certificate material
`Tls`; separate mutual-TLS ingress requirements retain their own policy. Generated-local
client trust, startup rendering and durable service activation are implemented; their
combined native qualification remains open.

The wallet also owns initial gateway setup as one ordered Configure, exact Operate
grant and exact Check grant, followed separately by the recorder policy's sole Set.
Both retain complete original policies, roles, UTC and fees through the same once-only
journal. Successful setup execution grants no current Serving authority; managed
coordination and native daemon qualification remain necessary.

The native gateway owner is separate from token-signing custody.
Gateway requests, quota inputs and receipts now have one canonical data-model owner;
each admission retains its original policy qualification so changed lease limits do
not reinterpret pending callbacks or exact replays. A gateway-generated serving-attempt
identity separates one HTTP worker's internal retries from a second worker replaying
the same caller nonce. Governed policy commitments bind
the network-derived gateway identity, limits, validity and independent operator and
observer controller keys. Core's bounded transition engine keeps permanent request
and token identities separate from live quota and expiry indexes. Its clocks come
from native execution, and delayed admission cannot renew the original lease.
The governed native instruction derives its execution from the exact directly signed
transaction. Genesis seeds a policy administrator; configured gateway scopes then
receive explicit operator permissions. Atomic protected World publication retains
original policies, admissions and mutation commitments through rotation and draining.
Six purpose-specific native Checks authenticate current qualification, historical admission,
current Serving, the exact pending prefix, acknowledgement and lease release. Historical
admission grants no new serving authority. Final Serving requires the original physical
attempt, acknowledged callback and unexpired original lease, plus current policy and
permissions. An opaque verifier authenticates the original signed executions and fresh Check
against one certified State cut. It revalidates before a short publication fence enclosing
the final synchronous admission handoff; subsequent HTTP transport is outside that fence.

Each native admission atomically retains a source-owned reputation delivery intent or an
explicit exclusion. Counted intents bind the original admission, source-time recorder policy
and complete unsigned append payload. Fresh certified Checks authorize the daemon to sign that
exact payload with its independent recorder credential; local files, queue acceptance and
process counters grant no delivery authority. Only committed delivery, expiry or an explicit
current-policy-manager cancellation closes a counted callback. Serving an accepted request
requires delivered reputation and acknowledgement. The former generic local stream-token
producer is removed; the separate PoR producer does not authorize native token delivery.

The daemon uses independent configured operator, observer and recorder software credentials
and rejects injected gateway providers. Startup performs live qualification; per-operation local identity
pins cannot replace each purpose-specific current proof. One absolute operation deadline,
default 30 seconds and configurable within 1..=60,000 milliseconds, starts before the worker
queue and covers admission, callback reconciliation, acknowledgement and final Serving.
Background recovery can defer a poll when native preparation selects exactly the one
pending callback that a live foreground request is delivering. A longer pending suffix
or an expired foreground request requires the ordinary signed check. If another
publication interrupts reputation verification, the daemon re-verifies the same signed
check under its original deadline before signing the retained append.
The bounded native expiry action never renews leases. Permanent acknowledgement and terminal
provenance distinguishes exact replay without local rollback authority. Disabling admission
in governed policy still permits authenticated callback and lease draining.

Token-signing receipt custody uses one journal over `iroha_fs` on Unix and Windows.
Exact ancestor and lock identities remain retained through the last receipt reader;
a bounded writer is consumed into an opaque sealed reader before receipt use.
Inventory, pinned bytes and rereads share finite configured resource admission.
This source portability removes the token issuer's Unix-only startup gate; it does
not qualify native Windows custody, the complete service graph or installed bundles.
Native protocol State continues to own signing permission, revocation and replay;
local journal contents cannot authorize recovery after a protocol-state rollback.

Combined candidate validation, original-deadline runtime completion and multi-replica
recovery remain open. Component coverage of Check, provider and Capture owners does not
qualify the full native service graph or cold-package fetch. Signed native releases and
reference-host twenty-run p95 measurements remain separate DX6/DX7 outcomes; the 30-second
admission budget is a configured limit, not measured latency evidence.

The committed `defaults/developer/network-profiles.nrt` supplies the Taira endpoint,
chain and address prefix selected by both packagers. Native bootstrap obtains genesis,
required epoch-boundary certificates and the recent decision through that public
origin. Bounded reads share the original deadline. Failures identify the selected
network and endpoint and preserve existing work for the same command's retry.
Combined live data space provisioning remains an acceptance requirement.

Use focused unit and native filesystem suites while developing; use real
four-global-plus-four-private node coverage for attachment and privacy. Every new
safety/liveness rule requires a deterministic simulator regression and named
mutation. Run applicable codec/ABI checks and release checks on one candidate.
Component passes alone do not close any whole-network acceptance goal.

`iroha_deploy::attachment` retains the selected child genesis and exact parent SNS
ownership generation, then advances its durable anchoring cursor only from original
parent ordinary-write proofs and independently verified finality. A prepared child
certificate or successful transaction submission does not advance that cursor.
Exact anchored replays require no new transaction. Restart revalidates retained
proofs, and incomplete custody or uncertain publication fails closed. The separate
wallet journal owns quoted signed transactions and the marker preceding their sole
dispatch. `AttachmentStore::advance_parent` now combines fresh parent observation,
approved endpoint/signer checks, exact quoted wallet preparation/recovery, original
carrier verification and durable receipt publication. It retains a pre-dispatch
checkpoint so later tip progress cannot prevent authenticating the original
carrier. Each replay turn verifies at most sixteen successors, persists its progress,
and joins the original carrier to an independently observed parent decision. Completion
publishes the receipt and clears pending work in one atomic update. Once an Applied
carrier is retained, recovery does not depend on a transaction-status endpoint keeping
that observation indefinitely.

The shared `relay_once` operation recovers pending work before polling a new child
certificate. Its local SDK source is restricted to an exact owner-token loopback
context and compares the registration with retained signed-genesis execution.
Only a contiguous native-verified compact successor can become a parent transaction;
local successor observations and confirmed parent receipts remain separate.

`provisioning::RemoteProvisioning` now coordinates the original signed private genesis,
separate parent owner wallet, certified parent state, canonical faucet and bounded paid SNS
requests. Its exact public funding policy and operation journals survive local reset.
Reopening rejects a different child, parent network, owner or funding authorization.
Once a namespace envelope exists, retry preserves that exact request; before signing,
an unsigned quote may refresh within the retained client allowance. A certified parent
observation after namespace completion selects the certified native World cut used to
authenticate the active lease owner and generation. Committed parent execution rechecks
that generation when applying registration; only its verified receipt establishes
anchoring. Provisioning and relay turns share absolute deadlines. The native supervisor,
Kagami command and Mochi profile picker call these shared owners. The installed CLI
attachment and execution check and the macOS desktop attachment check pass against
a faucet-enabled disposable parent. Live Taira qualification remains open. A retained
context rejects substituted endpoints, chain labels,
address prefixes and network identities without replacing its private ledger.

Update source-coupled specifications as behavior lands. Public guides belong in
the optional sibling `iroha-docs` repository. Keep `status.md` about current
health and `roadmap.md` about remaining outcomes; retain routine test receipts in
the change report rather than appending development history here.
