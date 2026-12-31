---
title: SoraFS AI Pre-screening & Quarantine
summary: SFM-4a implementation status for moderation reproducibility, honey-audit tooling, and remaining quarantine service gates.
---

# SoraFS AI Pre-screening & Quarantine

## Status

SFM-4a defines deterministic AI pre-screening before public SoraFS gateway
publication. The repository currently ships the reproducibility, corpus, local
model-registry admission/checkpointing, local deterministic screening-result
and quarantine evidence checkpointing, quarantine review/release evidence
checkpointing, local encrypted quarantine object-store/API/CLI
and operator-panel read-model foundation with a
`sorafs_moderation_operator` role gate,
reviewed-quarantine appeal finance handoff tooling,
finalized-chain moderation projections and orchestration,
payload-free bridge planning from the operator-panel read model,
local operator workflow service readback and quarantine mutation forwarding,
local browser operator UI,
local payload-free juror notification planning,
local payload-free juror notification delivery manifests,
local juror notification outbox/webhook delivery CLI automation,
local juror notification transport canary evidence tooling,
local payload-free commit/reveal coordination status,
local commit/reveal execution CLI automation,
local supervised commit/reveal executor job bundle generation,
local commit/reveal executor canary evidence tooling,
local payload-free operator workflow canary evidence tooling,
local AI pre-screening rollout evidence gate tooling,
local AI pre-screening rollout evidence collection planning,
local AI pre-screening dry-run evidence-contract export,
local AI pre-screening payload-free canary artifact builder,
standalone persistent model-registry service foundation, deterministic local
runner CLI output, bounded loopback HTTP service mode, unary gRPC service mode, supervised
bundle generation, HTTP canary evidence, deterministic local committee
aggregation CLI output, locked-manifest committee HTTP service foundation,
supervised committee bundle generation, committee canary evidence,
gateway-policy, honey-audit, and observability foundations.
The first-release runner executes manifest-bound canonical Norito integer model
artefacts; it does not derive scores from hashes, seeds, or an external ONNX
runtime. The local admission boundary now accepts only a canonical
runner-signed result under a governed single-signer policy or an exact
committee aggregate reconstructed from its complete bounded inventory of
canonical signed member results. It verifies signer uniqueness and
authorization/revocation, policy and model-manifest chains, subject and
evidence bindings, score/verdict consistency, freshness/future skew, quorum,
and replay/idempotency before atomically checkpointing a payload-free receipt
with the screening/quarantine projection. The authority bundle is canonical
Norito loaded from an absolute, bounded, no-follow regular file whose exact
BLAKE3 digest is pinned in `iroha_config`; request bodies cannot replace it.
This closes the local unsigned-admission path, but does not provide trained
production artefacts, deployed signer/committee isolation, or rollout
evidence.

Quarantine payload envelopes now use chunked
`iroha_crypto` ChaCha20-Poly1305 with a fresh random per-object DEK, unique
nonce prefix plus chunk index, immutable object/chunk metadata as AAD, atomic
envelope/index persistence, authenticated range reads, recovery validation,
and rotation by DEK rewrap only after every old ciphertext chunk and the full
payload digest authenticate. The DEK wrapper is a runtime-only
`ModerationQuarantineKeyWrapper` boundary for a deployment-selected,
authenticated key-custody provider. Every implementation must satisfy the same
qualification contract.
Enabling authenticated screening without that wrapper fails node startup.
On Linux and macOS the stock `irohad` launcher resolves this slot through the
fixed same-service-UID runtime-provider broker. Its canonical handshake pins the
configured provider qualification and active public key handle; bounded
wrap/unwrap calls requalify those values before and after use and never carry
provider credentials. The packaged broker boundary still needs a reviewed
deployment-owned key-wrapper implementation and operator credential.
`V1-BLOCK-AI-QUARANTINE-KMS-01` (a legacy identifier) therefore remains open;
tests-only wrappers, plaintext/manual wrapping, configuration or environment
keys, and unauthenticated fallback wrapping cannot close it. A qualified
software provider can.
The repository does not contain operator-supplied genuine trained and
calibrated canonical V1 model artefacts, and no deployed runner or committee
process-isolation attestation has been supplied. Checked-in manifests,
scorecards, and test model data are fixtures, not production model or
deployment evidence. A rollout can report `runtime_verified` isolation only
when an operator supplies the mandatory reviewed enforcement kind,
non-placeholder attestation digest, and verification timestamp captured from
the deployed runtime policy.
It does not yet ship captured deployed juror notification transport service
rollout evidence, captured deployed commit/reveal executor job rollout
evidence, or end-to-end release workflow as runnable services. The
`scripts/run_sorafs_ai_prescreen_rollout_evidence.py` planner composes the
existing canary commands, and
`scripts/check_sorafs_ai_prescreen_rollout_evidence.py` fails closed until the
deployed runner, committee, operator workflow, juror notification transport,
commit/reveal executor, moderation transparency source entries, Governance DAG
binding, and full workflow artifacts are captured. The gate also requires
committee evidence to match a valid runner's manifest id, runner hash, and
subject digest, and requires operator workflow, notification transport,
commit/reveal executor, transparency publication, and Governance DAG evidence
to carry the same `workflow_digest_hex` as the end-to-end workflow artifact, so
promotion packets cannot mix screening, operator, executor, transparency, or
governance records from different deployed moderation runs. Governance DAG
evidence must also carry a `policy_digest_hex` matching a valid runner
artifact, so the DAG policy surface is tied to the screening policy that was
actually deployed. Runner evidence must carry both `evidence_digest_hex` and
`policy_digest_hex` before it can anchor downstream Governance DAG policy
binding. Runner-bound, workflow-bound, and policy-bound mismatches mark the
offending artifact invalid in the summary instead of only blocking the top-level
promotion status. Valid juror-notification transport artifacts now
also surface their `manifest_body_blake3_hex` values as
`valid_notification_manifest_digests`, and valid commit/reveal executor
artifacts surface their execution-summary digests as
`valid_executor_summary_digests`, so the final aggregate production gate can
bind deployed transport and executor proof facts back to recognized artifact
fingerprints instead of trusting summary-only metadata. The aggregate
production-readiness gate also replays those lane-proven runner, workflow, and
policy bindings over recognized artifact fingerprints before final promotion:
committee artifacts must match `valid_runner_bindings`, workflow-bound operator,
notification, executor, transparency, and Governance DAG artifacts must match
`valid_workflow_digests`, and policy-bound Governance DAG artifacts must match `valid_policy_digests`. The AI prescreen gate fail-closes when more than one valid runner, workflow, notification manifest, executor summary, or policy anchor appears, and clears the mixed `valid_runner_bindings`, `valid_workflow_digests`, `valid_notification_manifest_digests`, `valid_executor_summary_digests`, or `valid_policy_digests` set before aggregate promotion can report ready. Committee artifacts also bind `result_count` to the unique canonical
`results[].name` inventory, require reviewed
`ai-prescreen-committee-result-*` labels without non-production markers, and
reject duplicate committee-result entries before promotion can report ready.
Runner and committee rollout evidence must also use a shipped moderation
screening verdict label: `pass`, `warn`, `quarantine`, `escalate`, or `block`.
Runner `combined_score_bps` and committee `aggregated_score_bps` evidence must
be integer basis-point scores in the inclusive `0..=10000` range before those
artifacts can anchor promotion readiness.
Operator workflow artifacts also bind `route_count` and `passed_route_count` to
the unique canonical `routes[].name` inventory and reject duplicate or unknown
route entries before promotion can report ready. Each route row must use the
reviewed `GET` method and the expected operator path for its route name and
quarantine id, and its URL must match the top-level `operator_url` plus that
reviewed route path before promotion can report ready. Operator route content
types must also match the reviewed route table, with JSON routes reporting
`application/json` and the browser UI reporting `text/html; charset=utf-8`;
every route response must include a `body_blake3_hex` digest alongside its
positive body-byte count.
Runner, committee, operator workflow, optional operator-route, and juror
notification webhook URL fields are validated with the shared SoraFS URL
preflight before external evidence can report ready, so userinfo, query strings,
encoded traversal, encoded separators, encoded drive prefixes, and
secret-looking host/path components cannot enter accepted staged evidence.
Juror notification transport artifacts also bind `probe_count` and
`accepted_count` to the unique canonical `probes[].delivery_id` inventory and
require reviewed `ai-prescreen-notification-delivery-*` labels without
non-production markers, at least one accepted notification delivery, and
coverage for both shipped `submit_commit` and `submit_reveal` actions before
promotion can report ready. Each probe's dedup key must also be unique, bound
to its reviewed delivery ID, and accompanied by one of those shipped actions
plus non-empty case, round, and juror identifiers.
Notification probe
byte counts must also be well-formed: notification bodies require positive byte
counts, webhook response byte counts must be non-negative, and malformed
byte-count evidence blocks the artifact before promotion can report ready.
Duplicate notification delivery probes are rejected before promotion can report
ready. Operator workflow route responses likewise require positive body-byte
counts. Moderation transparency producer evidence binds `producer_count` to
the unique canonical `producers[].source_kind` inventory, requires every
reviewed moderation source kind, and rejects duplicate or unknown producers
before promotion can report ready. Each producer must carry a canonical
production service id, an `internal:*` producer route, a durable provenance
digest, and a verified durable checkpoint. The evidence also requires
`generic_public_ingress_absent=true`; no live generic source-entry probe is
accepted as producer evidence.
Commit/reveal executor artifacts also bind `artifact_count` and
`passed_artifact_count` to the unique canonical `artifacts[].name` inventory and
require the reviewed executor bundle to cover `executor.env` and `run.sh`.
The checker also binds `executor.env` to an `env` artifact at `executor.env`
and `run.sh` to a `script` artifact at `run.sh`. Commit/reveal executor
evidence must also use the reviewed `sorafs-moderation-ballots-executor`
service identity before promotion can report ready. Duplicate or unknown
artifact entries are rejected before promotion can report ready. Swapped-path
or mislabeled artifact entries are also rejected before promotion can report
ready. Executor bundle metadata, bundle artifact byte counts, execution-summary
byte counts, and
commit/reveal/tally action counts are validated, and the per-action counts must
sum to `action_count` before executor evidence can be accepted.
Notification manifest paths, commit/reveal executor artifact paths,
execution-summary paths, and transparency payload paths must also be
archive-portable after repeated percent-decoding, so encoded traversal, hidden
separators, drive prefixes, and URI-scheme-like components cannot enter
accepted staged evidence.
Governance DAG artifacts also bind `producer_count` to the unique canonical
`producers[].name` inventory and `edge_count` to the unique canonical
`edges[].name` inventory and the required governance producer inventory,
require reviewed `ai-prescreen-governance-edge-*` labels without
non-production markers and edges covering every required producer, and reject
duplicate or unknown producer entries plus duplicate edge, malformed edge-label,
or inflated edge-count entries before promotion can report ready. End-to-end workflow artifacts also require
`workflow_id` to match a reviewed lowercase `sfm-4a-*` label without
non-production markers, bind `step_count` and `passed_step_count` to the unique
canonical `steps[].name` inventory, require reviewed steps to cover every
required end-to-end workflow phase, and reject duplicate or unknown
workflow-step entries before promotion can report ready.

Implemented locally:

- `crates/iroha_data_model/src/sorafs/moderation.rs` defines
  `ModerationReproManifestV1`, `ModerationReproBodyV1`,
  `ModerationModelArtifactV1`, `ModerationModelFingerprintV1`,
  `ModerationModelScoreV1`, `ModerationThresholdsV1`,
  `ModerationReproSignatureV1`, and `AdversarialCorpusManifestV1` with Norito
  encode/decode support and validators for schema version, model coverage,
  canonical body-digest derivation, bounded canonical artifact paths/resources,
  canonical model/signer ordering, duplicate signers, and governance signatures.
- `sorafs_cli moderation validate-repro --manifest=PATH [--format=json|norito]`
  validates governance-signed reproducibility manifests.
- `sorafs_cli moderation validate-corpus --manifest=PATH [--format=json|norito]`
  validates adversarial corpus manifests before gateway adoption.
- `sorafs_cli moderation registry-serve --state=PATH` runs a standalone
  persistent HTTP model-registry service. `GET /healthz` and
  `GET /v1/sorafs/moderation/model-registry/status` report the state checkpoint,
  digest, counts, and disabled outbound-network posture;
  `GET /v1/sorafs/moderation/model-registry` returns bounded snapshot readback;
  `POST /v1/sorafs/moderation/model-registry/repro-manifests` and
  `POST /v1/sorafs/moderation/model-registry/corpora` admit base64 canonical
  Norito manifests, validate them with the data-model validators, reject
  conflicting manifest ids, and atomically persist the Norito checkpoint after
  each accepted mutation.
- `sorafs_cli moderation run-local --manifest=PATH --artifact-root=DIR --payload=PATH --subject=ID
  --screened-at=UNIX_SECS` validates a governance-signed reproducibility
  manifest, verifies the measured runner executable and every canonical model
  artifact, executes the bounded integer feature/linear/calibration engine, and
  emits aggregate plus per-model JSON compatible with
  `POST /v1/sorafs/moderation/screening-results`.
- `sorafs_cli moderation runner-serve --manifest=PATH --artifact-root=DIR
  [--format=json|norito] [--listen=LOOPBACK:PORT] [--max-body-bytes=N]
  [--max-payload-bytes=N]` locks the
  same governance-signed reproducibility manifest into a bounded local HTTP
  runner service. `GET /healthz` and
  `GET /v1/sorafs/moderation/runner/status` report the active manifest and
  model engine's no-outbound-I/O posture and the need for process-level network
  policy; `POST /v1/sorafs/moderation/runner/screen`
  accepts `subject`, base64 payload bytes, and explicit `screened_at_unix`,
  then returns the same deterministic Torii-compatible screening JSON as
  `run-local`. HTTP bodies are capped at 16 MiB, headers at 16 KiB, active
  connections at 64, and malformed framing, transfer encoding, duplicate
  lengths/hosts, trailing bytes, and non-canonical request metadata fail closed.
- `sorafs_cli moderation runner-grpc-serve` exposes the same engine over unary
  gRPC with a global 32-screen in-flight limit, per-connection concurrency
  limit, bounded request decoding, and a 1 MiB encoded-response cap.
- `sorafs_cli moderation runner-bundle --manifest=PATH --artifact-root=DIR
  [--format=json|norito] --bundle-out=DIR` validates the same locked
  reproducibility manifest and emits a supervised local HTTP runner deployment
  bundle: manifest and verified artifact copies, `runner.env`, executable `run.sh`, systemd unit,
  launchd plist, README, and
  `sorafs.moderation.runner.bundle.v1` metadata JSON.
- `sorafs_cli moderation runner-canary --manifest=PATH
  [--format=json|norito] --runner-url=URL --payload=PATH --subject=ID
  --screened-at=UNIX_SECS --generated-at-unix=UNIX_SECS --deployment-id=ID
  --environment=production --deployment-context-reviewed=true
  --process-isolation-enforcement=KIND
  --process-isolation-attestation-digest=HEX32
  --process-isolation-verified-at=UNIX_SECS --process-isolation-reviewed=true`
  probes a deployed locked-manifest HTTP runner,
  verifies status and screening responses against the manifest id, runner hash,
  payload digest, score range, and threshold-derived verdict, and emits
  payload-free `sorafs.moderation.runner.rollout_evidence.v1` JSON for rollout
  archives.
- `sorafs_cli moderation committee-run --manifest=PATH [--format=json|norito]
  --quorum=N --result=PATH [--result=PATH...]` validates the same
  governance-signed reproducibility manifest, rejects payload-bearing result
  JSON, verifies all local runner outputs share the locked manifest id, runner
  hash, subject, digest, score range, and threshold-derived verdict, and emits
  payload-free `sorafs.moderation.committee.aggregate.v1` JSON using a
  deterministic median score under the requested quorum.
- `sorafs_cli moderation committee-serve --manifest=PATH
  [--format=json|norito] --quorum=N` locks the same manifest and quorum into a
  bounded local HTTP committee service. `GET /healthz` and
  `GET /v1/sorafs/moderation/committee/status` report the active manifest,
  quorum, aggregation rule, and the honest
  `network_capable_process_policy_required` posture; `POST
  /v1/sorafs/moderation/committee/aggregate` accepts payload-free runner result
  JSON arrays and returns the same deterministic committee aggregate JSON as
  `committee-run`. One aggregation accepts at most 64 result records; local
  result files are individually capped at 128 KiB and use stable no-follow
  reads.
- `sorafs_cli moderation committee-bundle --manifest=PATH
  [--format=json|norito] --quorum=N --bundle-out=DIR` validates the locked
  reproducibility manifest and emits a supervised local HTTP committee
  deployment bundle: manifest copy, `committee.env`, executable `run.sh`,
  systemd unit, launchd plist, README, and
  `sorafs.moderation.committee.bundle.v1` metadata JSON.
- `sorafs_cli moderation committee-canary --manifest=PATH
  [--format=json|norito] --committee-url=URL --quorum=N --result=PATH
  [--result=PATH...] --generated-at-unix=UNIX_SECS --deployment-id=ID
  --environment=production --deployment-context-reviewed=true
  --process-isolation-enforcement=KIND
  --process-isolation-attestation-digest=HEX32
  --process-isolation-verified-at=UNIX_SECS --process-isolation-reviewed=true`
  probes a deployed locked-manifest HTTP committee service,
  verifies status and payload-free aggregate responses against the manifest id,
  runner hash, quorum, deterministic median aggregate, score range, and
  threshold-derived verdict, and emits payload-free
  `sorafs.moderation.committee.rollout_evidence.v1` JSON for rollout archives.
  Runner and committee canary response bodies are capped at 1 MiB even when a
  peer omits or lies about `Content-Length`.
- `sorafs_node::NodeHandle` admits validated moderation reproducibility
  manifests and adversarial corpus manifests into a local model registry,
  rejects conflicting manifest ids, keys corpus manifests by canonical Norito
  BLAKE3 digest, returns deterministic registry snapshots for operator
  plumbing, and checkpoints the registry under the SoraFS data directory when
  storage is enabled.
- Torii exposes the local registry through
  `GET /v1/sorafs/moderation/model-registry?limit=N`,
  `POST /v1/sorafs/moderation/model-registry/repro-manifests`, and
  `POST /v1/sorafs/moderation/model-registry/corpora`; admission requests carry
  base64 canonical Norito manifests and require X-Iroha canonical app
  authentication.
- `iroha sorafs moderation registry list --limit N`,
  `iroha sorafs moderation registry submit-repro --manifest PATH
  [--format=json|norito]`, and `iroha sorafs moderation registry
  submit-corpus --manifest PATH [--format=json|norito]` wrap the local model
  registry readback and signed admission endpoints. Submit commands validate
  JSON or Norito inputs and send canonical Norito manifest bytes to Torii.
- `sorafs_node::NodeHandle` authenticates canonical runner-signed results or
  exact committee aggregates against the config-pinned authority, commits
  replay-scoped admission receipts with BLAKE3 authority/record digests, creates
  pending local quarantine records for `quarantine` and `escalate` verdicts,
  advances those records through reviewed and released states with operator
  metadata, exports/restores validated duplicate-checked snapshots, and
  checkpoints them under `moderation-screening/screening-snapshot.to` when
  SoraFS storage is enabled.
- Torii exposes the local screening/quarantine evidence surface through
  canonical-authenticated `POST /v1/sorafs/moderation/screening-results`,
  bounded `GET /v1/sorafs/moderation/screening-results?limit=N`, and bounded
  `GET /v1/sorafs/moderation/quarantine?limit=N`. These public lists omit who
  reviewed or released a record and their notes; the operator routes return
  them. The screening POST requires a
  non-zero idempotency key plus canonical Norito `signed_result` evidence or a
  `committee_aggregate` and its complete signed-member inventory; unsigned
  local screening JSON is rejected. Canonical-authenticated
  accounts assigned the `sorafs_moderation_operator` role can call
  `POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review` and
  `POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/release` to
  advance local queue state. The same role gate protects
  `POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/object`, which
  seals base64 payload bytes into the local encrypted object store after
  digest verification, and `GET` on the same path, which verifies the envelope
  and returns `payload_b64` for authorized operators. Object notes are reserved
  and must be absent; private metadata belongs inside the encrypted payload.
  The only plaintext media metadata is an optional coarse exact-match V1
  content-type allowlist. The same role gate also
  protects
  `GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/operator-panel?limit=N`,
  which bundles the quarantine record, encrypted-object metadata status,
  matching finalized-chain appeal/case projections, operator routes, and
  next-action hints without returning payload bytes.
- `iroha sorafs moderation screening submit --input authenticated-screening.json`
  submits a non-zero idempotency key, canonical evidence kind, canonical
  padded-base64 Norito authority, and the complete signed-member inventory when
  required through the signed Torii screening admission endpoint. The obsolete
  unsigned local-runner JSON request shape is not retained. `iroha sorafs
  moderation screening list --limit N` prints bounded local screening-record
  readback JSON.
- Native moderation ISIs, queries, and committed events are the sole authority
  for appeal, eligibility, sortition, assignment, activation, commit,
  challenge, reveal, finalization, and no-show state. The finalized-chain
  orchestrator reconciles those projections, submits governed maintenance
  transactions, and delivers terminal settlement/publication work through
  durable idempotent boundaries.
- `iroha::client` and `iroha sorafs moderation ballots
  list|get|events|commit|reveal|tally` read finalized chain projections and
  typed committed events or submit exact caller-signed, one-instruction native
  transactions. Commit and reveal commands reject caller timestamps and juror
  identities that do not match the transaction authority.
- `iroha::client` and `iroha sorafs transparency cycles|explorer|tokens` wrap
  local transparency readback. Operator tooling can list published cycles,
  fetch a cycle or entry proof, and read the local explorer snapshot and
  proof-token issuance index. Trusted in-process producers own source-entry
  creation; no generic public source-kind-selected ingest endpoint or CLI
  command exists.
- `iroha::client` and `iroha sorafs appeals pricing
  config|status|quote` plus `iroha sorafs appeals finance` wrap the local
  appeal pricing, asset-lock deposit, settlement, reconciliation, and finance
  report readback endpoints. Pricing quotes validate JSON locally; finance
  mutations use canonical Iroha request signing; deposit readback normalizes
  32-byte escrow ids; report, weekly-rollup, and settlement-receipt readbacks
  support bounded `limit` queries.
- Torii exposes canonical-authenticated
  `POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/appeal-handoff`
  to turn a reviewed local quarantine record into a baseline appeal pricing
  quote, quote-bound appeal finance deposit request, deterministic
  quarantine-evidence hash, and native `OpenAssetLock` instruction for payer
  signing. Pending or released quarantine records fail closed.
- `iroha sorafs moderation quarantine appeal-handoff --quarantine-id HEX
  --input appeal-handoff.json` wraps that local handoff endpoint. The command
  validates the 16-byte quarantine id, rejects empty payload files,
  canonicalizes JSON before signing, and prints the handoff response.
- After the payer submits the handoff's native `OpenAssetLock` instruction and
  ledger confirmation is available, appeal intake uses an exact
  caller-signed `SubmitSorafsModerationAppeal` transaction. No quarantine-local
  compatibility endpoint or command is retained.
- `iroha sorafs moderation quarantine list|review|release` wraps the local
  quarantine readback and transition endpoints. Review and release commands use
  canonical Iroha request signing, validate 16-byte quarantine ids, default the
  operator identity to the configured CLI account, and submit explicit
  transition timestamps. `iroha sorafs moderation quarantine object store|read`
  wraps the local encrypted payload object endpoints, reads store payload bytes
  from `--payload-file`, rejects empty payload files, signs store/read requests,
  and prints object metadata or `payload_b64` readback JSON.
  `iroha sorafs moderation quarantine operator-panel --quarantine-id HEX
  [--limit N]` wraps the local operator-panel read model and prints a
  payload-free workflow view for operator tooling.
  `iroha sorafs moderation quarantine bridge-plan --quarantine-id HEX
  [--limit N]` reads the same operator-panel view and emits a
  `sorafs.moderation.quarantine.bridge_plan.v1` JSON plan with ordered
  handoff, native moderation transaction, finalized-read, and transparency CLI
  actions while rejecting any response that unexpectedly contains payload
  bytes.
  `iroha sorafs moderation quarantine operator-serve
  [--listen HOST:PORT] [--limit N] [--max-body-bytes N]` runs a local
  payload-free HTTP operator workflow service with health/status,
  operator-panel, and bridge-plan routes backed by the signed Torii
  operator-panel read model. The service rejects request bodies, rejects
  malformed quarantine ids, forwards no payload bytes, and fails closed if
  upstream operator-panel JSON unexpectedly includes `payload_b64`. The same
  service also exposes a payload-free juror notification plan route that derives
  per-juror commit/reveal status, signing accounts, Torii routes, and CLI
  command templates from finalized-chain case projections without embedding
  private commit or reveal payloads. A companion payload-free juror notification
  delivery manifest route emits deterministic operator-managed delivery records
  with dedup keys, subjects, message bodies, signed Torii routes, and CLI
  command templates for external mail/webhook/scheduler dispatch.
  `iroha sorafs moderation quarantine notifications deliver --manifest PATH
  [--out-dir DIR] [--webhook-url URL]` reads that payload-free manifest,
  validates every notification keeps private payload flags disabled, writes
  canonical outbox JSON files and/or POSTs each notification to a webhook, and
  emits payload-free delivery evidence with notification and response body
  hashes instead of archiving message bodies.
  `iroha sorafs moderation quarantine notifications canary --manifest PATH
  --webhook-url URL [--out PATH]` probes a deployed notification transport
  webhook with the same payload-free manifest and emits
  `sorafs.moderation.juror_notifications.transport_canary.v1` evidence with
  per-probe status, notification hashes, and response hashes, including failed
  probes, without archiving message or response bodies. A
  payload-free commit/reveal coordination status route reports quorum state,
  missing commit/reveal jurors, next actions, and tally-ready request templates
  without embedding private juror payloads. It also
  exposes POST forwarding routes for
  review, release, and appeal-handoff requests; those routes require JSON
  bodies, reject `payload_b64`, canonicalize appeal payloads before forwarding,
  and use the configured CLI account as the default review/release actor when
  omitted. Native moderation actions are never synthesized from operator
  service JSON.
  `iroha sorafs moderation quarantine operator-canary --operator-url URL
  --quarantine-id HEX [--limit N] [--out PATH]` probes deployed operator
  workflow health/status, browser UI, operator-panel, bridge-plan, juror-plan,
  juror-notifications, and commit-reveal-status routes, verifies the expected
  schemas and UI marker, rejects any response that includes payload bytes, and
  emits payload-free `sorafs.moderation.quarantine.operator_canary.v1`
  evidence without copying response bodies into the archive.
- `sorafs_node::NodeHandle` can seal quarantined payload bytes into a local
  encrypted Norito envelope under the SoraFS data directory, persist a separate
  object index checkpoint, reload it on restart, verify plaintext digests
  against quarantine records, and fail closed on tampered envelopes.
- `sorafs_cli moderation honey-audit` probes configured gateways with digests
  blocked by the promoted compliance catalog and emits JSON/Markdown evidence
  for policy enforcement.
- `fixtures/documentation/ai_moderation_calibration_manifest_202602.json`,
  `fixtures/documentation/ai_moderation_calibration_scorecard_202602.json`, and
  `fixtures/documentation/ai_moderation_perceptual_registry_202602.json` provide the
  committed calibration and registry fixtures.
- `specs/sorafs/reports/ai_moderation_calibration_202602.md` records the
  canonical calibration report.
- Gateway Authorization Records support moderation directives and slugs through
  `GarModerationDirectiveV1`, `GarModerationAction`, GAR v2 policy parsing, and
  Torii gateway policy checks.
- Torii CID lookup can report local moderation hits, while gateway fetch policy
  still blocks serving when required moderation directives are absent. The CID
  lookup metadata response also bounds embedded site-file listings with
  `limit` (default 50, max 500) while preserving full file counts and
  truncation metadata for operator tooling.
- Torii exposes authenticated governed-compliance feed and status reads plus
  account-signed `stage`, `acknowledge`, `promote`, and `rollback` mutations
  under `/v1/sorafs/gateway/compliance`. Catalogs are bounded,
  predecessor-bound, and threshold-signed; no local catalog pack or unsigned
  readback route is part of V1.
- `dashboards/grafana/ministry_moderation_overview.json` and
  `dashboards/alerts/ministry_moderation_rules.yml` provide the moderation
  ingest, latency, drift, and manifest-health monitoring story.

Not shipped locally:

- Captured deployed juror notification transport service rollout evidence and
  deployed commit/reveal executor job rollout evidence.
- End-to-end ingest -> quarantine -> appeal -> transparency workflow services
  and the corresponding live evidence bundle required by
  `scripts/check_sorafs_ai_prescreen_rollout_evidence.py`.

## Target Architecture

The production service remains a staged rollout target:

| Component | Responsibility | Local state |
|-----------|----------------|-------------|
| Model registry | Stores model artifacts, reproducibility manifests, calibration datasets, and hashes. | Local Torii admission/readback, client/CLI admission tooling, node snapshot/checkpoint foundation, and standalone persistent `registry-serve` HTTP service foundation exist. |
| AI runner | Executes approved models deterministically and emits model scores. | Deterministic integer `run-local` CLI, bounded loopback `runner-serve` HTTP mode, unary `runner-grpc-serve` gRPC foundation, supervised HTTP runner bundle, and `runner-canary` rollout evidence tooling exist. Torii now requires canonical signed results under the config-pinned governed policy; production signer packaging and deployed isolation evidence remain open. |
| Committee orchestrator | Aggregates model outputs and yields `pass`, `quarantine`, or `escalate`. | Threshold schema, calibration report, local `committee-run` quorum aggregation, locked-manifest `committee-serve` HTTP aggregation, supervised committee bundle generation, and `committee-canary` tooling exist. Torii admits an aggregate only by reconstructing it from the complete bounded, unique, policy-authorized signed member set. |
| Quarantine store | Stores flagged content and metadata under moderation access controls. | Local quarantine evidence records, chunked ChaCha20-Poly1305 payload envelopes, per-object DEKs, authenticated ranges, atomic recovery, role-gated object APIs, and rewrap are present. Standard `irohad` has a strict authenticated broker path for a deployment-owned wrapper, but no reviewed production key-wrapper implementation or operator credential is checked in; `V1-BLOCK-AI-QUARANTINE-KMS-01` remains open under its legacy identifier. |
| Moderation bridge | Hands escalations to appeal and transparency workflows. | Reviewed-quarantine appeal handoff, finalized-chain moderation projections/orchestration, caller-signed native moderation submission, juror notification planning, delivery manifests, outbox/webhook delivery CLI automation and transport canary tooling, commit/reveal coordination, supervised executor tooling, appeal pricing/deposit readback, transparency readback, and trusted in-process source producers exist; durable production boundary deployment and live rollout evidence remain gates. |

## Data Model

The shipped reproducibility manifest records the runner and model fingerprints
that gateways should require before adopting a moderation committee:

```norito
struct ModerationReproManifestV1 {
    body: ModerationReproBodyV1,
    signatures: Vec<ModerationReproSignatureV1>,
}

struct ModerationReproBodyV1 {
    schema_version: u16,
    manifest_id: [u8; 16],
    manifest_digest: Digest32,
    runner_hash: Digest32,
    runtime_version: String,
    issued_at_unix: u64,
    seed_material: ModerationSeedMaterialV1,
    thresholds: ModerationThresholdsV1,
    models: Vec<ModerationModelFingerprintV1>,
    notes: Option<String>,
}

struct ModerationThresholdsV1 {
    quarantine: u16,
    escalate: u16,
}

struct ModerationModelArtifactV1 {
    schema_version: u16,
    engine: DeterministicLinearV1,
    feature_profile: ByteHistogramAndBigramV1,
    model_id: [u8; 16],
    max_input_bytes: u32,
    max_operations: u64,
    working_memory_bytes: u32,
    bias: i64,
    weights: Vec<i32>, // exactly 512
    calibration: Vec<ModerationCalibrationKnotV1>,
}
```

Integer V1 uses 256 normalized byte-frequency features and 256 stable
adjacent-byte bins, signed fixed-point weights, and a monotonic piecewise-linear
calibration curve. It allocates one fixed 4 KiB feature array, uses checked
integer arithmetic only, and combines model scores with canonical half-up
weighted rounding. Fingerprints commit the portable relative path, exact byte
length, canonical artefact digest, behaviour digest, engine/profile, curve
length, and exact input/operation/memory ceilings. The loader rejects symlinks,
hard-link aliases, path traversal, root/file identity changes, non-canonical
Norito bytes, digest mismatches, and runner executable hash mismatches before
binding a listener.
`seed_material` remains signed calibration provenance and is deliberately not an
inference input.

The adversarial corpus manifest records digest families and variants used for
honey-probe and regression testing. These structures are validation artifacts;
they do not execute models or store quarantined payloads.

The local screening checkpoint stores the authenticated authority kind/digest,
non-zero idempotency key, payload-free receipt, metadata, and digests derived
from runner-signed or committee-authorized evidence. It does not execute
models. `quarantine` and `escalate` verdicts enqueue local evidence records that
can be reviewed and released through authenticated Torii endpoints.
Quarantined payload bytes are split into bounded independently authenticated
chunks and sealed with a fresh random per-object DEK. The envelope persists
only the non-secret deployment-provider key handle and context-bound wrapped DEK;
provider credentials and plaintext DEKs are never config or checkpoint data.
The plaintext digest must match the queue record, and rewrap authenticates all
old chunks and that full digest before atomically replacing the wrapped DEK.
The local Torii object endpoint returns base64 readback only after canonical
request authentication, `sorafs_moderation_operator` role authorization, and
envelope verification. Provider diagnostics, plaintext payloads, and private
notes are redacted from API errors and logs.

## Gateway Policy Integration

GAR v2 carries moderation directives:

- `allow`, `warn`, `quarantine`, and `block` moderation actions.
- Moderation slugs that must be present on gateway requests before content is
  served.
- Torii gateway policy checks that fail closed with `moderation_required` when
  content requires moderation evidence and the request lacks accepted slugs.

Honey-audit tooling exercises this policy path by probing gateway providers with
known denied digests. Operators should archive the emitted JSON/Markdown reports
with governance evidence for the active moderation cohort.

## Operator CLI

Shipped commands:

```bash
cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation validate-repro --manifest moderation-repro.to --format norito

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation validate-corpus --manifest fixtures/documentation/ai_moderation_perceptual_registry_202602.json

iroha sorafs moderation registry submit-repro \
  --manifest moderation-repro.to \
  --format norito

iroha sorafs moderation registry submit-corpus \
  --manifest adversarial-corpus.to \
  --format norito

iroha sorafs moderation registry list --limit 25

iroha sorafs moderation ballots list --limit 25

iroha sorafs moderation ballots get \
  --case-id case-401 \
  --round-id round-7 \
  --limit 25

iroha sorafs moderation ballots events \
  --since 0 \
  --limit 25

iroha sorafs moderation ballots commit \
  --payload ballot-commit.to \
  --format norito

iroha sorafs moderation ballots reveal \
  --payload ballot-reveal.to \
  --format norito

iroha sorafs moderation ballots tally \
  --case-id case-401 \
  --round-id round-7

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation run-local \
  --manifest moderation-repro.to \
  --artifact-root moderation-models \
  --format norito \
  --payload quarantined-candidate.bin \
  --subject cid:bafy... \
  --screened-at <unix-seconds> \
  --json-out screening-result.json

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation runner-serve \
  --manifest=moderation-repro.to \
  --artifact-root=moderation-models \
  --format=norito \
  --listen=127.0.0.1:9194 \
  --max-body-bytes=16777216 \
  --max-payload-bytes=16777216

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation runner-grpc-serve \
  --manifest=moderation-repro.to \
  --artifact-root=moderation-models \
  --format=norito \
  --listen=127.0.0.1:9199 \
  --max-body-bytes=16777216 \
  --max-payload-bytes=16777216

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation registry-serve \
  --state=artifacts/sorafs-moderation-registry/registry-state.to \
  --listen=127.0.0.1:9198 \
  --max-body-bytes=16777216 \
  --snapshot-limit=500

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation runner-bundle \
  --manifest=moderation-repro.to \
  --artifact-root=moderation-models \
  --format=norito \
  --bundle-out=artifacts/sorafs-moderation-runner \
  --listen=127.0.0.1:9194 \
  --max-body-bytes=16777216 \
  --max-payload-bytes=16777216

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation runner-canary \
  --manifest=moderation-repro.to \
  --format=norito \
  --runner-url=http://127.0.0.1:9194 \
  --payload=canary-payload.bin \
  --subject=cid:bafy... \
  --screened-at=<unix-seconds> \
  --generated-at-unix=<unix-seconds> \
  --deployment-id=ai-prescreen-production-YYYYMMDD \
  --environment=production \
  --deployment-context-reviewed=true \
  --process-isolation-enforcement=systemd_ip_filter \
  --process-isolation-attestation-digest=<64-lowercase-hex-runtime-attestation-digest> \
  --process-isolation-verified-at=<unix-seconds> \
  --process-isolation-reviewed=true \
  --json-out=runner-rollout-evidence.json

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation committee-run \
  --manifest=moderation-repro.to \
  --format=norito \
  --quorum=2 \
  --result=runner-a.json \
  --result=runner-b.json \
  --json-out committee-aggregate.json

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation committee-serve \
  --manifest=moderation-repro.to \
  --format=norito \
  --quorum=2 \
  --listen=127.0.0.1:9196 \
  --max-body-bytes=1048576

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation committee-bundle \
  --manifest=moderation-repro.to \
  --format=norito \
  --quorum=2 \
  --bundle-out=artifacts/sorafs-moderation-committee \
  --listen=127.0.0.1:9196 \
  --max-body-bytes=1048576

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation committee-canary \
  --manifest=moderation-repro.to \
  --format=norito \
  --committee-url=http://127.0.0.1:9196 \
  --quorum=2 \
  --result=runner-a.json \
  --result=runner-b.json \
  --generated-at-unix=<unix-seconds> \
  --deployment-id=ai-prescreen-production-YYYYMMDD \
  --environment=production \
  --deployment-context-reviewed=true \
  --process-isolation-enforcement=systemd_ip_filter \
  --process-isolation-attestation-digest=<64-lowercase-hex-runtime-attestation-digest> \
  --process-isolation-verified-at=<unix-seconds> \
  --process-isolation-reviewed=true \
  --json-out=committee-rollout-evidence.json

cargo run -p sorafs_orchestrator --bin sorafs_cli -- \
  moderation honey-audit \
  --manifest-id=<hex32> \
  --honey=<digest_hex> \
  --provider name=<alias>,provider-id=<hex32>,gateway-key=<ed25519-public-key-hex>,base-url=https://gateway.example/,stream-token-file=<absolute-path-of-owner-only-token-file>

iroha sorafs moderation quarantine list --limit 25

iroha sorafs moderation screening submit --input screening-result.json

iroha sorafs moderation screening list --limit 25

iroha sorafs moderation quarantine review \
  --quarantine-id <hex16> \
  --reviewed-by <operator> \
  --reviewed-at @<unix-seconds> \
  --notes "reviewed for local release workflow"

iroha sorafs moderation quarantine release \
  --quarantine-id <hex16> \
  --release-authority <operator> \
  --released-at @<unix-seconds> \
  --notes "released after local review"

iroha sorafs moderation quarantine object store \
  --quarantine-id <hex16> \
  --payload-file quarantined.bin \
  --captured-at @<unix-seconds> \
  --content-type application/octet-stream \
  --notes "sealed local payload"

iroha sorafs moderation quarantine object read \
  --quarantine-id <hex16>

iroha sorafs moderation quarantine operator-panel \
  --quarantine-id <hex16> \
  --limit 25

iroha sorafs moderation quarantine bridge-plan \
  --quarantine-id <hex16> \
  --limit 25

iroha sorafs moderation quarantine appeal-handoff \
  --quarantine-id <hex16> \
  --input appeal-handoff.json

iroha sorafs appeals pricing config

iroha sorafs appeals pricing status

iroha sorafs appeals pricing quote \
  --input appeal-pricing-quote.json

iroha sorafs appeals finance deposits create \
  --input appeal-deposit-request.json

iroha sorafs appeals finance deposits confirm \
  --input appeal-deposit-confirm.json

iroha sorafs appeals finance deposits get \
  --escrow-id <hex32>

iroha sorafs appeals finance deposits settle \
  --input appeal-deposit-settlement.json

iroha sorafs appeals finance deposits reconcile \
  --input appeal-deposit-reconciliation.json

iroha sorafs appeals finance deposits submit-settlement \
  --input appeal-settlement-submission.json

iroha sorafs appeals finance reports --limit 25

iroha sorafs appeals finance weekly-rollups --limit 25

iroha sorafs appeals finance settlement-receipts --limit 25
```

The moderation ballot commands read finalized-chain projections and committed
events. Commit and reveal payloads can be JSON or Norito, but are validated,
embedded in the matching native instruction, signed by the configured
transaction authority, and submitted as a versioned Norito
`SignedTransaction`. The `registry-serve` command exposes the
model-registry admission and bounded snapshot surface as a standalone persistent
HTTP service backed by a Norito checkpoint; admission requests use base64
canonical Norito manifests and remain payload-free. The `runner-serve` command exposes the
same manifest-, executable-, and artifact-locked integer scoring path as `run-local` over loopback HTTP;
its screening endpoint requires an explicit timestamp and returns
Torii-compatible screening-result JSON. The `runner-bundle` command generates
the supervised HTTP runner artifacts operators install with systemd or launchd
after pinning the audited `sorafs_cli` binary path in `runner.env`; the generated
systemd unit restricts IP traffic to loopback, while direct/launchd operation
still requires an equivalent process sandbox. The
`runner-canary` command captures payload-free rollout evidence from a deployed
HTTP runner by checking status and screening responses against the locked
manifest. It requires reviewed external runtime-isolation evidence and never
promotes the runner's own deliberately unverified process-isolation status into
a deployment attestation. It does not replace the gRPC runner. The `committee-run`
command aggregates payload-free runner outputs under a validated manifest and
quorum using a deterministic median score. The `committee-serve` command locks
the same manifest and quorum into a bounded local HTTP committee service for
status readback and payload-free aggregation requests. The `committee-bundle`
command generates supervised HTTP committee artifacts operators install with
systemd or launchd after pinning the audited `sorafs_cli` binary path in
`committee.env`. The `committee-canary` command captures payload-free rollout
evidence from a deployed HTTP committee service by checking status and aggregate
responses against the locked manifest and deterministic local aggregation. It
has the same mandatory external runtime-isolation evidence gate because the
committee process is network-capable even though its listener is loopback-only.
The
screening submit/list and quarantine list/review/release commands operate on the local Torii evidence
queue. The object store/read commands operate on the local encrypted payload object API.
Review/release and object store/read calls must be signed by an account
assigned the `sorafs_moderation_operator` role. The operator-panel command
reads the local payload-free workflow view for one quarantine record, and the
bridge-plan command converts that view into deterministic next CLI actions for
handoff, caller-signed native moderation, finalized readback, and transparency
automation. The operator-serve command
serves a browser operator UI at `/` and
`/v1/sorafs/moderation/operator-panel/ui`, exposes the same payload-free
operator-panel and bridge-plan views over a local HTTP service for operator
tooling, adds a payload-free juror-plan view that reports per-juror commit and
reveal readiness with signed Torii routes and CLI command templates, adds a
payload-free juror-notifications view that emits deterministic delivery records
for operator-managed mail/webhook/scheduler dispatch, adds a payload-free
commit-reveal-status view that reports quorum readiness, missing jurors, and
tally-ready native-transaction templates, and forwards only signed local
quarantine review, release, and appeal-handoff POSTs after rejecting payload
bytes. It has no JSON mutation route for appeal intake, commit, reveal, or
finalization. `iroha sorafs moderation ballots execute --status PATH
[--commit-payload PATH...] [--reveal-payload PATH...] [--submit-tally]` reads
the payload-free coordination status, validates local commit/reveal payload
files against the pending juror lists and configured signer identity, submits
only pending caller-signed native transactions through Torii, and emits
transaction hashes without printing private reveal payload internals. `iroha sorafs
moderation ballots executor-bundle --status PATH --bundle-out DIR
[--commit-payload PATH...] [--reveal-payload PATH...] [--submit-tally]` now
generates a payload-free scheduled executor job bundle with `executor.env`,
executable `run.sh`, systemd service/timer files, launchd plist, README, and
`sorafs.moderation.ballots.executor_bundle.v1` metadata without copying private
commit/reveal payload files. `iroha sorafs moderation ballots executor-canary
--bundle DIR [--execution-summary PATH] [--out PATH]` now verifies a generated
executor bundle plus an optional payload-free `ballots execute` summary,
records artifact hashes, scheduler checks, summary hashes, and pass/fail
status, and emits `sorafs.moderation.ballots.executor_canary.v1` evidence
without archiving private payload files or response bodies. These commands and
service do not replace deployed juror notification transport or captured live
executor job evidence.
The `operator-canary` command captures payload-free rollout evidence from a
deployed operator workflow service by checking health/status, browser UI,
operator-panel, bridge-plan, juror-plan, juror-notifications, and
commit-reveal-status routes for expected schemas and payload-free responses.
The quarantine appeal-handoff command operates on reviewed local quarantine
records and returns a quote-bound deposit request plus native asset-lock
instruction. Once the deposit is committed, appeal intake is an exact
caller-signed native moderation transaction; no JSON compatibility bridge is
available. The appeal pricing and finance commands operate on the Torii appeal
handoff surface. Pricing quote, handoff, and finance mutation commands read
JSON payload files, reject empty payloads, and re-encode JSON canonically
before submission; finance mutation, deposit readback, and handoff calls use
canonical Iroha request signing. These commands do not replace the
finalized-chain moderation orchestrator or its durable downstream boundaries.

## Observability

Implemented local observability:

- Calibration and corpus evidence fixtures in `fixtures/documentation/`.
- Calibration report under `specs/sorafs/reports/`.
- Grafana dashboard `dashboards/grafana/ministry_moderation_overview.json`.
- Prometheus alert rules and tests under `dashboards/alerts/`.

Reserved production metrics:

- `sorafs_ai_screening_requests_total{verdict}`.
- `sorafs_ai_screening_latency_seconds_bucket`.
- `sorafs_ai_model_score_bucket{model}`.
- `sorafs_ai_quarantine_backlog`.
- `sorafs_ai_manifest_version_current`.

Dashboards may keep reserved panels for production rollout, but release
evidence must distinguish shipped validation/honey-audit tooling and local
screening/quarantine evidence checkpoints plus review/release API state from a
live governance-evidence rollout and production quarantine workflow.

## Remaining Production Gates

- Finish `V1-BLOCK-AI-QUARANTINE-KMS-01` (legacy identifier): inject a reviewed
  deployment-owned implementation of `ModerationQuarantineKeyWrapper` into the
  packaged runtime-provider broker using runtime-only credentials. Prove
  provider-outage, config/runtime mismatch, wrong key/tag/AAD, chunk
  reorder, restart recovery, rotation/rewrap, and rollback behavior. The stock
  client and broker protocol are present and fail closed, but the repository
  intentionally supplies no deployment-qualified backend or credential.
- Collect a payload-free live evidence bundle with
  `scripts/run_sorafs_ai_prescreen_rollout_evidence.py` and require it to pass
  `scripts/check_sorafs_ai_prescreen_rollout_evidence.py`, covering runner,
  committee, operator workflow, juror notification transport, commit/reveal
  executor, moderation transparency source entries, Governance DAG binding,
  and end-to-end workflow artifacts.
- Promote local screening/quarantine evidence into the production runner and
  committee workflow with live governance evidence.
- Capture live operator workflow evidence from deployed `operator-canary` runs
  for the shipped browser UI,
  role-gated encrypted quarantine object API, local operator-panel read model,
  local operator workflow service including juror-plan and
  juror-notifications and commit-reveal-status readback, and documented role
  provisioning runbook.
- Wire deployed bridge automation to operate juror notification transport jobs,
  run the shipped notification transport canary against the deployed transport,
  install/run the generated commit/reveal executor job bundles, run the shipped
  executor canary against captured payload-free execution summaries, and publish
  transparency entries from the
  shipped reviewed-quarantine appeal handoff, finalized moderation events,
  juror-plan, juror-notifications delivery/canary, commit-reveal-status, and
  caller-signed native executor paths.
- Wire live quarantine/escalation producers into the shipped Governance DAG and
  trusted in-process transparency producer boundary, then capture durable
  producer-provenance evidence.
- Add end-to-end tests covering ingest, quarantine, review, release, appeal, and
  transparency publication.
- Update the portal and OpenAPI/operator docs only after the above commands and
  services exist.

## Rollout Status

Completed local foundations:

- Define governance-signed reproducibility manifests and validators.
- Define adversarial corpus manifests and validators.
- Provide deterministic local runner CLI output for Torii screening-result
  admission fixtures.
- Provide manifest/executable/artifact-locked loopback HTTP runner service mode
  using the bounded deterministic integer engine. The engine performs no
  outbound I/O; process enforcement is supplied by the generated systemd unit
  or an operator-equivalent sandbox.
- Provide supervised local HTTP runner deployment bundle generation for
  systemd/launchd installation of the locked-manifest runner service.
- Provide payload-free HTTP runner canary evidence that verifies deployed
  status and screening responses against the locked reproducibility manifest,
  while requiring reviewed external runtime-isolation attestation metadata.
- Provide local deterministic committee aggregation over payload-free runner
  results under a validated reproducibility manifest and quorum.
- Provide locked-manifest local HTTP committee aggregation service endpoints for
  status and payload-free quorum aggregation.
- Provide supervised local HTTP committee deployment bundle generation for
  systemd/launchd installation of the locked-manifest committee service.
- Provide payload-free HTTP committee canary evidence that verifies deployed
  status and aggregate responses against the locked reproducibility manifest and
  deterministic local aggregation, while requiring reviewed external
  runtime-isolation attestation metadata.
- Admit validated reproducibility and corpus manifests into a local model
  registry snapshot and Norito checkpoint.
- Expose canonical-authenticated Torii endpoints for local model registry
  admission and bounded readback.
- Provide local client and CLI commands for model-registry admission/readback,
  including canonical Norito conversion from JSON or Norito manifest input.
- Provide client and CLI commands for finalized moderation case/event readback
  plus exact caller-signed native commit/reveal/finalization transactions,
  including canonical Norito conversion from JSON or Norito payload input.
- Provide local client and CLI commands for appeal pricing quote/config/status,
  asset-lock deposit create/confirm/get/settle/reconcile/submit-settlement,
  and bounded finance report, weekly-rollup, and settlement-receipt readback.
- Provide local Torii, client, and CLI reviewed-quarantine appeal handoff that
  derives quote-bound deposit requests and native asset-lock instructions.
- Require handoff-bound confirmed deposits to enter moderation only through
  caller-signed `SubmitSorafsModerationAppeal` transactions.
- Persist deterministic local screening-result and pending-quarantine evidence
  snapshots, with Torii admission/readback endpoints for screening results and
  quarantine records.
- Require canonical runner signatures or an exact reconstructable committee
  aggregate at Torii admission, under a digest-pinned canonical Norito authority
  bundle from `iroha_config`, with signer/quorum/policy/manifest/binding,
  freshness, score/verdict, revocation, replay, and idempotency validation.
- Provide local CLI commands for authenticated signed-result/exact-committee
  admission and bounded readback; the client validates non-zero idempotency,
  canonical evidence-kind/member cardinality, bounded canonical padded base64,
  and emits only the V1 request shape.
- Advance local quarantine records through role-gated reviewed and released
  states with checkpointed operator metadata.
- Seal quarantined payload bytes into chunked ChaCha20-Poly1305 object
  envelopes with fresh per-object DEKs, unique per-chunk nonces, immutable
  metadata AAD, atomic persistence, authenticated ranges, recovery validation,
  full-ciphertext authentication before DEK rewrap, and a persisted object
  index. The deployment-selected key wrapper remains runtime-injected and has no
  plaintext/manual, configuration-key, or environment-key production fallback.
- Expose canonical-authenticated and `sorafs_moderation_operator` role-gated
  Torii object store/readback for local encrypted quarantine payloads.
- Provide local CLI commands for quarantine queue listing, review, release, and
  encrypted object store/readback.
- Provide local Torii, client, and CLI operator-panel readback that bundles a
  quarantine record, encrypted-object metadata status, matching finalized
  moderation cases, operator routes, and next-action hints without payload
  bytes.
- Provide local CLI bridge planning from the operator-panel read model into
  ordered payload-free handoff, native moderation, finalized readback, and
  transparency actions.
- Provide local payload-free HTTP operator workflow service routes for health,
  operator-panel readback, and bridge-plan generation backed by the signed
  Torii operator-panel view.
- Provide local payload-free juror notification planning from the operator-panel
  finalized-case view into per-juror commit/reveal status, native Torii routes,
  and CLI command templates.
- Provide local payload-free juror notification delivery manifests with
  deterministic dedup keys and operator-managed dispatch records for external
  mail/webhook/scheduler transports.
- Provide local juror notification outbox/webhook delivery CLI automation with
  payload-free delivery evidence and response body hashes.
- Provide local juror notification transport canary evidence tooling with
  payload-free probe status, notification hashes, and response hashes.
- Provide local payload-free commit/reveal coordination status with quorum
  readiness, missing-juror lists, and tally-ready request templates.
- Provide local commit/reveal executor CLI automation that consumes the
  payload-free coordination status, submits only pending local commit/reveal
  payload files as caller-signed native transactions, can submit governed
  finalization transactions, and emits payload-free transaction hashes.
- Provide local supervised commit/reveal executor job bundle generation with
  `executor.env`, executable `run.sh`, systemd service/timer files, launchd
  plist, README, and payload-free metadata without copying private payload
  files.
- Provide local commit/reveal executor canary evidence tooling that verifies
  generated bundle artifacts and optional payload-free execution summaries
  without archiving private payload files or response bodies.
- Provide local browser operator UI routes backed by the payload-free operator
  workflow service.
- Provide local operator workflow service POST forwarding for signed
  quarantine review, release, and appeal-handoff requests, with JSON body
  validation and payload-byte rejection. Native moderation actions are
  caller-signed transactions, never operator-service JSON mutations.
- Provide local operator workflow canary evidence tooling that probes deployed
  health/status, browser UI, operator-panel, bridge-plan, juror-plan,
  juror-notifications, and commit-reveal-status routes without archiving
  payload bytes.
- Provide `scripts/check_sorafs_ai_prescreen_rollout_evidence.py` as a
  payload-free promotion gate over deployed runner, committee, operator
  workflow, juror notification transport, commit/reveal executor, moderation
  trusted moderation transparency producer, Governance DAG, and end-to-end
  workflow evidence;
  cross-artifact runner/workflow binding failures are reflected on the
  offending artifacts in the emitted summary. The aggregate
  production-readiness gate rechecks those exported summary relationships before
  final promotion: runner-bound committee fingerprints must match
  `valid_runner_bindings`, workflow-bound fingerprints must match
  `valid_workflow_digests`, and policy-bound Governance DAG fingerprints must match `valid_policy_digests`. The AI prescreen gate fail-closes when more than one valid runner, workflow, notification manifest, executor summary, or policy anchor appears, and clears the mixed `valid_runner_bindings`, `valid_workflow_digests`, `valid_notification_manifest_digests`, `valid_executor_summary_digests`, or `valid_policy_digests` set before aggregate promotion can report ready. Committee artifacts also bind
  `result_count` to the unique canonical `results[].name` inventory, require
  reviewed `ai-prescreen-committee-result-*` labels without non-production
  markers, and reject duplicate committee-result entries before promotion can
  report ready. Runner
  and committee artifacts must use reviewed `cid:*` subject references without
  non-production markers and reject unshipped verdict labels before promotion
  can report ready. Operator workflow artifacts also
  bind `route_count` and `passed_route_count` to the unique canonical
  `routes[].name` inventory and reject duplicate or unknown route entries
  before promotion can report ready, while requiring the reviewed `GET` method
  and exact route path plus matching `operator_url`-rooted URL for each
  operator route name, the reviewed JSON/browser content types, and a response
  body digest for every route. Juror notification transport artifacts
  bind delivery probes to reviewed `ai-prescreen-notification-delivery-*`
  labels without non-production markers and require accepted `submit_commit`
  plus `submit_reveal` delivery coverage with positive notification byte counts
  and non-negative webhook response byte counts, commit/reveal executor artifacts require the reviewed
  `executor.env` and `run.sh` bundle files with exact path and kind bindings
  plus the reviewed `sorafs-moderation-ballots-executor` service identity while
  rejecting unknown, swapped-path, mislabeled artifact names, malformed bundle
  metadata byte counts, invalid execution-summary byte counts, and
  commit/reveal/tally action totals that do not sum to `action_count`,
  moderation transparency producer evidence requires every reviewed source
  kind, rejects unknown or duplicate producers, requires canonical internal
  producer identities/routes plus durable provenance and checkpoint evidence,
  and proves that generic public ingress is absent.
  Transparency publication artifacts must explicitly set
  `payload_bytes_included` and `private_payloads_included` to `false` before
  promotion can report ready.
  AI pre-screen payload-safety artifacts must also explicitly set
  `payload_bytes_included` and `private_payloads_included` to `false` on
  operator workflow, juror notification transport, commit/reveal executor,
  transparency publication, Governance DAG, end-to-end workflow, and their
  nested route, producer, artifact, and execution-summary records; executor
  artifacts must set `private_payload_files_copied` to `false` before
  promotion can report ready.
  Governance DAG artifacts reject unknown
  producers and malformed `ai-prescreen-governance-edge-*` labels, and
  end-to-end workflow artifacts require every required workflow phase while
  rejecting unknown step names before promotion can report ready. The checker
  exports its required top-level payload fields as `EVIDENCE_REQUIRED_FIELDS`.
- Provide `scripts/run_sorafs_ai_prescreen_rollout_evidence.py` as the
  collection planner/runner that composes existing runner, committee, operator,
  notification, executor, and transparency canaries before invoking the gate;
  its dry-run JSON includes the checker-backed `evidence_contract` map with the
  schema and required payload fields for every SFM-4a evidence kind, and the
  runner validates the schema-closed collection plan, external evidence map,
  evidence contract, and command steps before dry-run output or live canaries.
  It requires a pre-collected `--transparency-producer-evidence` artifact and
  validates its schema, freshness, deployment context, durable provenance, and
  absence of generic public ingress before dry-run output or live canaries.
- Provide `scripts/build_sorafs_ai_prescreen_canary.py` as a fail-closed
  payload-free non-runner SFM-4a canary builder for operator workflow, juror
  notification transport, commit/reveal executor, Governance DAG, and
  end-to-end workflow artifacts. Runner and committee evidence must come from
  their deployed live-probe commands (`runner-canary` and `committee-canary`),
  and transparency producer evidence must come from trusted internal producers;
  the builder cannot synthesize any of those external facts. The non-runner
  builder requires reviewed deployment context, workflow digest bindings,
  and generated notification
  delivery labels in the `ai-prescreen-notification-delivery-*` production
  family, `--probe-count` covers both shipped notification actions by default
  and must continue to cover them, complete operator
  route/transparency source/Governance DAG
  producer/workflow-step coverage where applicable,
  reviewed `--workflow-id` labels matching the gate's `sfm-4a-*` production
  shape,
  duplicate/unknown rejection for reviewed operator routes, transparency
  source kinds, Governance DAG producers, and workflow steps before writing,
  Governance DAG `--edge-count` binding to the required producer inventory,
  reviewed `ai-prescreen-governance-edge-*` edge labels without non-production
  markers, commit/reveal executor action-count breakdowns that sum to
  `--action-count`, and
  shared URL preflight for operator and webhook URLs so
  userinfo, query strings, fragments, encoded traversal/separators/drive
  prefixes, URI-like path tokens, and secret-looking host/path components fail
  before evidence is written, and
  validates every generated artifact through
  `scripts/check_sorafs_ai_prescreen_rollout_evidence.py` before writing.
  Checked-in response-file examples cover the end-to-end workflow anchor,
  juror notification transport, and commit/reveal executor canaries. Valid
  transport and executor artifacts publish their notification-manifest and
  execution-summary digests in the lane summary for aggregate production
  binding checks.
- Provide moderation validation CLI commands.
- Provide standalone persistent HTTP model-registry service admission/status and
  bounded snapshot endpoints backed by a Norito checkpoint.
- Provide unary gRPC runner service status/screening endpoints backed by the
  same verified integer runner foundation, with bounded decoding/encoding and a
  hard in-flight work limit. Torii's governed signed-result admission is
  shipped; production runner signer custody and deployment evidence remain
  open.
- Provide honey-audit gateway probing.
- Provide calibration fixtures, report, dashboards, and alert rules.
- Wire GAR moderation directives into gateway policy checks.
- Use governed gateway compliance feed/status readback for operator audits.

Remaining rollout work is captured deployed juror notification transport
service rollout evidence, captured deployed commit/reveal executor job rollout
evidence, and a live bundle that passes the AI pre-screening rollout evidence
gate, not the local
manifest/corpus validators, deterministic local runner CLI output,
verified local HTTP runner service mode, supervised HTTP runner bundle
generation, unary gRPC runner foundation, HTTP runner canary rollout
evidence tooling, local committee aggregation CLI, local committee aggregation
HTTP service, supervised committee bundle generation, HTTP committee canary
rollout evidence tooling,
model-registry admission/checkpoint foundation, standalone persistent
model-registry HTTP service, Torii registry endpoints, finalized-chain
moderation projection/orchestrator and caller-signed client/CLI foundation,
local screening/quarantine evidence
checkpointing, readback, and review/release API transitions, honey-audit tool,
local encrypted quarantine object-store/API/CLI foundation, local quarantine CLI
commands, local quarantine operator role gate, local appeal
pricing/deposit/readback client/CLI bridge, local
reviewed-quarantine appeal handoff and native appeal intake, local
operator-panel read model, local bridge-plan CLI, local payload-free operator
workflow service, local signed operator workflow mutation forwarding, local
payload-free juror notification planning, local payload-free juror notification
delivery manifests, local juror notification outbox/webhook delivery CLI
automation, local juror notification transport canary evidence tooling, local
payload-free commit/reveal coordination status, local commit/reveal executor
CLI automation, local supervised commit/reveal executor job bundle generation,
local commit/reveal executor canary evidence tooling, local operator workflow
canary evidence tooling, local AI pre-screening rollout evidence gate and
collection planner/dry-run evidence-contract export, local AI pre-screening
payload-free canary artifact builder, documented operator role-provisioning
runbook, GAR policy plumbing, governed compliance feed/status readback, or
observability fixtures.
