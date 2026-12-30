# Stream-token range lease lifecycle

Owners: Torii `stream_token_enforcement`, `stream_token_cleanup` and
`api/stream_token_body`. This local lifecycle does not authenticate a lease;
`StreamTokenAdmissionCaptureV1` retains exact canonical request, qualification,
record, callback and acknowledgement validation. The production provider and
independent custody/state/observer integrations require separate qualification.

One contiguous CAR range uses one authenticated lease and charges all its
payload bytes before readback. The gateway client can combine up to 32 chunks
and 8 MiB within one file and the signed byte budget. Each range still needs
its own native admission, ordered callback, acknowledgement, current Serving
proof and terminal cleanup. This protocol provides no offline grant or
deferred quota settlement.

On a fresh Accepted request with a counted reputation callback, no due expiry
and no callback backlog, the native gateway makes seven serial signed
submissions before serving. It submits `Admit`, checks `Admission`, checks the
ordered `Pending` prefix, appends the reputation entry, checks its terminal
disposition, submits `Acknowledge` and checks `Serving`. The post-append
disposition check uses a fresh `Admission` subject.
The independent `BeforeAdmission` custody observation still signs a fresh
challenge against certified history. Lease cleanup separately submits
`ReleaseLease` and checks `Released`. Actual latency depends on consensus and
the available operation deadline.

Pre-admission recovery prepares the complete pending read against current
finality, policy and permissions. Empty work skips a scheduling transaction.
Any nonempty prefix requires a signed Check, even when another local admission
is in progress. A racing predecessor is authenticated and drained before the
required record's callback. Startup and explicit reconciliation always sign.

The recorder receives the original move-only `Admission` proof for this
request. It checks its State owner, policy, operator, observer, complete
request and deadline. After the prefix poll, Core reauthenticates the original
signed Check against current finalized history, time and recorder permission
before signing the exact original append. A failed handoff cannot issue a
replacement Check. Background recovery authenticates its own source.

For the caller's own pending Accepted record, the final `Serving` Check verifies
the exact original acknowledgement execution and delivered reputation entry
alongside the request, policy, permissions and live lease. A queue result alone
cannot prove any of these. Recovery, rejections and already acknowledged
replays retain a separate `Acknowledged` Check to classify the original write.

Before submitting optional `Expire`, the native provider checks the earliest
indexed expiry through the original operation deadline. An empty prefix skips
a maintenance transaction. This local hint grants no permissions. Admission
independently checks the due index, quota and current authority at execution.
A racing expiry or an incomplete maintenance batch can still deny admission.

All synchronous serving custody checks and terminal admission/callback work run
through the configured query/heavy physical worker. Cancellation of the awaiting
request retains those permits until the physical call ends. Before an Accepted
external admission, Torii reserves one cleanup ticket. Static rejections have no
lease and need no ticket; external quota rejections return the unused ticket.
A static rejection (a missing, malformed, wrongly signed or wrong-key-version
token) is answered locally: it identifies no token holder, owns no reputation
append and creates no native admission, so anonymous requests cannot make the
gateway sign or wait on transactions. Violations by an authenticated token are
still admitted natively.
A returned Accepted record is owned before fallible window checks or telemetry.

`admission_max_pending` additionally bounds local reserved/queued cleanup tickets
(K, default 65,536). This is a separate local resource ceiling, not a change to
token cardinality, stream quotas or external outbox capacity. One receiver runs
one physical release, so at most K queued/reserved records plus one in flight
exist. Bodies retain tickets through application consumption, error or drop;
query/heavy permits are not held for the stream lifetime. Drop only transfers
the known record into its reserved queue slot; it does not call the provider,
create tasks or acquire a blocking mutex.

The receiver is a Torii critical worker registered in startup rollback and
shutdown joining. It owns minimal queue/health state and work's capture, never
`AppState`. Shutdown rejects new tickets and closes admission to the queue while
draining pre-existing tickets and joining physical releases. An unresolved
release makes exactly one attempt, fences local Accepted admission and signals
supervised shutdown; existing records continue draining. Unexpected receiver
loss fences immediately, including loss before its first poll. Pending records
are accounted once; an already claimed physical operation alone settles its
actual acknowledgement or failure. A valid late acknowledgement remains valid
without restoring the failed receiver's health.

The body's immutable window contains the exact record's validation and exclusive
expiry times plus a conservative monotonic deadline anchored before the worker's
wall-clock validation sample. Slow admission cannot start a fresh relative
lifetime at response creation. Body production requires wall time at least the
validated time and below expiry, and monotonic time below that retained deadline.
The response owner stops producing further application bytes at detected expiry
or shutdown. Already handed-off Hyper/socket bytes cannot be retracted; this is
not a global hard real-time guarantee. An unpolled body conservatively retains
its ticket until consumption or drop.

A provider may commit admission and then fail callback/acknowledgement without
returning its record. Existing durable reconciliation and independently
authenticated lease expiry remain that case's recovery bound; no local release
or successful acknowledgement is invented. Expiry is also the bound for known
unresolved releases. Arbitrary synchronous providers can hang, so this contract
does not promise finite shutdown or an end-to-end ceremony deadline. Queue
capacity and release throughput require real deployment load qualification;
signed test fixtures and bounded gates do not establish it.
