#!/usr/bin/env bash
set -euo pipefail

EXPECTED_VERUS_VERSION="0.2026.05.31.5dd6d83"
EXPECTED_VERUS_TOOLCHAIN_VERSION="1.95.0"
EXPECTED_VSTD_VERSION="0.0.0-2026-05-31-0205"
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
VERUS_LOG="${REPO_ROOT}/target/formal/sumeragi_v2/verus.log"

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

command -v verus >/dev/null 2>&1 || {
  echo "verus ${EXPECTED_VERUS_VERSION} is required in PATH" >&2
  exit 1
}
command -v cargo-verus >/dev/null 2>&1 || {
  echo "cargo-verus ${EXPECTED_VERUS_VERSION} is required in PATH" >&2
  exit 1
}

actual_version="$(verus --version | awk '/Version:/ {print $2; exit}')"
if [[ "$actual_version" != "$EXPECTED_VERUS_VERSION" ]]; then
  echo "expected Verus ${EXPECTED_VERUS_VERSION}, found ${actual_version:-unknown}" >&2
  exit 1
fi

actual_toolchain="$(verus --version | awk '/Toolchain:/ {print $2; exit}')"
if [[ "${actual_toolchain%%-*}" != "$EXPECTED_VERUS_TOOLCHAIN_VERSION" ]]; then
  echo "expected Verus Rust toolchain ${EXPECTED_VERUS_TOOLCHAIN_VERSION}, found ${actual_toolchain:-unknown}" >&2
  exit 1
fi

platform="$(verus --version | awk '/Platform:/ {print $2; exit}')"
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    expected_verus_sha256="f11f8a863103a3c8fcaf27e6189edfdba31081516591365b5e29b0a66f570451"
    expected_cargo_verus_sha256="f918c6229c8d714640c9c9ec3d60b9c1d2e0aafc09bba8ff037332b04f85d078"
    ;;
  Linux-x86_64)
    expected_verus_sha256="c5911ee43c7a92c49a48d2c8646c604d252a38c71c87bda88ad4d33eb9e7e0fc"
    expected_cargo_verus_sha256="42a79c9afd700f8312a9ac7ab212070723e71beeb07f5ab855453010455bdc6d"
    ;;
  *)
    expected_verus_sha256="${SUMERAGI_VERUS_SHA256:-}"
    expected_cargo_verus_sha256="${SUMERAGI_CARGO_VERUS_SHA256:-}"
    if [[ -z "$expected_verus_sha256" || -z "$expected_cargo_verus_sha256" ]]; then
      echo "no pinned Verus checksums for host $(uname -s)-$(uname -m) (${platform:-unknown}); set SUMERAGI_VERUS_SHA256 and SUMERAGI_CARGO_VERUS_SHA256" >&2
      exit 1
    fi
    ;;
esac

actual_verus_sha256="$(sha256_file "$(command -v verus)")"
actual_cargo_verus_sha256="$(sha256_file "$(command -v cargo-verus)")"
if [[ "$actual_verus_sha256" != "$expected_verus_sha256" ]]; then
  echo "Verus binary checksum mismatch for ${platform}" >&2
  exit 1
fi
if [[ "$actual_cargo_verus_sha256" != "$expected_cargo_verus_sha256" ]]; then
  echo "cargo-verus binary checksum mismatch for ${platform}" >&2
  exit 1
fi

if ! rg -q "vstd = \{ version = \"=${EXPECTED_VSTD_VERSION}\", optional = true \}" \
  "$REPO_ROOT/crates/iroha_sumeragi_core/Cargo.toml"; then
  echo "iroha_sumeragi_core must pin vstd ${EXPECTED_VSTD_VERSION}" >&2
  exit 1
fi

if rg -n '\b(assume|admit)\s*\(|external_body|external_[[:alnum:]_]*specification|assume_specification' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src"; then
  echo "unreviewed Verus trust escape hatch found in iroha_sumeragi_core" >&2
  exit 1
fi

# TimeoutIntent is safety-critical for view closure and replay. Keep its WAL
# guard derived from the carried vote/context/QC primitives; a compressed
# caller-supplied validity or high-QC-match bit would reopen the projection
# gap even if the downstream theorem remained satisfiable.
if rg -U -n '(?s)TimeoutIntent\s*\{[^}]*\b(local_vote_valid|high_reference_matches)\b' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
  echo "TimeoutIntent WAL guard contains a caller-supplied predicate" >&2
  exit 1
fi
if ! rg -q 'pub proof fn timeout_intent_guard_is_derived_from_vote_and_frozen_context' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
  echo "TimeoutIntent primitive-guard proof is missing" >&2
  exit 1
fi

# Local Prepare and Commit intents are constructed by the reducer and must be
# checked from their vote fields, not from a projection-supplied validity bit.
if rg -U -n '(?s)(PrepareIntent|LockAndCommit)\s*\{[^}]*\blocal_vote_valid\b' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
  echo "Prepare/Commit WAL guard contains a caller-supplied validity predicate" >&2
  exit 1
fi
for proof in \
  prepare_intent_guard_is_derived_from_vote_and_frozen_context \
  lock_and_commit_guard_is_derived_from_vote_and_frozen_context; do
  if ! rg -q "pub proof fn ${proof}" \
    "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
    echo "Prepare/Commit primitive-guard proof ${proof} is missing" >&2
    exit 1
  fi
done

# Proposal, QC, TC, and decision admissibility must be derived from exact
# protocol-object contents.  Compressed validity, leader, justification,
# disjointness, or quorum booleans would let projection extraction authorize a
# transition without exposing the evidence that Verus is meant to check.
if rg -U -n '(?s)WalRecordProjection\s*\{.*\b(local_leader_valid|justification_safe|certificate_valid|signers_disjoint|quorum_valid)\b' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
  echo "WAL projection contains a compressed protocol-validity predicate" >&2
  exit 1
fi
for proof in \
  proposal_intent_guard_is_derived_from_frozen_context \
  observe_prepare_guard_derives_exact_qc_validation \
  lock_and_commit_guard_is_derived_from_vote_and_frozen_context \
  install_timeout_guard_derives_exact_grouped_tc_validation \
  decision_guard_derives_exact_commit_qc_validation; do
  if ! rg -q "pub proof fn ${proof}" \
    "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
    echo "primitive protocol guard proof ${proof} is missing" >&2
    exit 1
  fi
done
if ! rg -U -q '(?s)CertificateProjection\s*\{[^}]*signatures:\s*Seq<SignatureEvidenceProjection>' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
  echo "QC projection must expose exact ordered signer/signature evidence" >&2
  exit 1
fi
if ! rg -U -q '(?s)TimeoutCertificateProjection\s*\{[^}]*groups:\s*Seq<TimeoutGroupProjection>' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
  echo "TC projection must expose exact ordered signature groups" >&2
  exit 1
fi

# The live WAL append uses the same verified typestate and must keep the exact
# write -> flush -> sync transition sequence before acknowledgement.
for proof in \
  wal_append_typestate_receipt_has_unique_order \
  wal_append_typestate_rejects_out_of_order; do
  if ! rg -q "pub proof fn ${proof}" \
    "$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"; then
    echo "WAL append typestate proof ${proof} is missing" >&2
    exit 1
  fi
done
if ! rg -U -q '(?s)let mut append_stage = WAL_APPEND_STAGE_PLANNED;.*io\.write_all\(.*advance_wal_append_stage\(append_stage, WAL_APPEND_OPERATION_WRITE\).*io\.flush\(\).*advance_wal_append_stage\(append_stage, WAL_APPEND_OPERATION_FLUSH\).*io\.sync_data\(\).*advance_wal_append_stage\(append_stage, WAL_APPEND_OPERATION_SYNC\).*wal_append_stage_acknowledged\(append_stage\)' \
  "$REPO_ROOT/crates/iroha_sumeragi_core/src/wal.rs"; then
  echo "production WAL append no longer follows the verified write/flush/sync typestate" >&2
  exit 1
fi

# Keep the explicit Verus-to-TLA action-name table from silently drifting.
# This is a spelling/existence guard, not a claim that two independently
# parsed action bodies are already proved equivalent.
tla_core="$REPO_ROOT/docs/formal/sumeragi_v2/SumeragiV2Core.tla"
verus_model="$REPO_ROOT/crates/iroha_sumeragi_core/src/verus_proofs.rs"
for action in \
  BeginLocalProposal BeginPrepare BeginObservePrepare BeginLockCommit \
  BeginTimeout BeginInstallTC BeginDecision PersistProposal PersistPrepare \
  PersistObservePrepare PersistLockCommit PersistTimeout PersistInstallTC \
  PersistDecision DeliverProposal DeliverVote DeliverQC DeliverTimeout \
  DeliverTC FetchBody StoreBody ValidateBody CompleteProposalSignature \
  CompleteVoteSignature CompleteTimeoutSignature FormPrepareQC FormCommitQC \
  FormTC ApplyDecision; do
  if ! rg -q "^${action}\\(" "$tla_core"; then
    echo "mapped TLA+ action ${action} is missing from SumeragiV2Core.tla" >&2
    exit 1
  fi
  if ! rg -q "^[[:space:]]*${action}," "$verus_model"; then
    echo "mapped TLA+ action ${action} is missing from verus_proofs.rs" >&2
    exit 1
  fi
done

cd "$REPO_ROOT"
mkdir -p "$(dirname -- "$VERUS_LOG")"

# Repository policy keeps Cargo.lock out of this first-release workspace. Local
# agents and CI runners with nightly Cargo can route resolver state to an
# external path without weakening the pinned Verus/Rust toolchain used for the
# actual proof compilation.
cargo_verus=(cargo)
if [[ -n "${SUMERAGI_VERUS_LOCKFILE_PATH:-}" ]]; then
  case "$SUMERAGI_VERUS_LOCKFILE_PATH" in
    /*) ;;
    *)
      echo "SUMERAGI_VERUS_LOCKFILE_PATH must be absolute" >&2
      exit 1
      ;;
  esac
  mkdir -p "$(dirname -- "$SUMERAGI_VERUS_LOCKFILE_PATH")"
  cargo_verus=(
    cargo +nightly -Z lockfile-path
    --config "resolver.lockfile-path=\"${SUMERAGI_VERUS_LOCKFILE_PATH}\""
  )
fi

# A clean target is intentional.  Pinned vstd uses reviewed trusted
# specifications, so root-only forwarding is required: `--no-cheating` applies
# to this crate while dependencies are still verified under their upstream
# trust policy.  The source scan remains a defense against unsupported syntax
# that a future Verus parser might otherwise stop classifying as cheating.
if [[ -z "${CARGO_TARGET_DIR:-}" ]]; then
  CARGO_TARGET_DIR="$(mktemp -d "${TMPDIR:-/tmp}/sumeragi-v2-verus.XXXXXX")"
  trap 'rm -rf -- "$CARGO_TARGET_DIR"' EXIT
  export CARGO_TARGET_DIR
fi

"${cargo_verus[@]}" verus verify -p iroha_sumeragi_core --features verus \
  --fwd-verus-args-to roots -- \
  --rlimit 60 \
  --expand-errors \
  --no-cheating \
  2>&1 | tee "$VERUS_LOG"
