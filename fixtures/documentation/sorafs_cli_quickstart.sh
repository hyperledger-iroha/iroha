#!/usr/bin/env bash
set -euo pipefail

SORA_PAYLOAD=${SORA_PAYLOAD:-""}
# Pin a reviewed absolute deadline and reuse it for reproducible artifacts.
# Native registration needs more than 24 hours after finalized submission.
SORA_RETENTION_EPOCH=${SORA_RETENTION_EPOCH:-""}
SORA_OUTPUT_DIR=${SORA_OUTPUT_DIR:-"artifacts"}
TORII_URL=${TORII_URL:-""}
SORA_AUTHORITY=${SORA_AUTHORITY:-""}
SORA_PRIVATE_KEY_FILE=${SORA_PRIVATE_KEY_FILE:-""}
SORA_CHUNKER_HANDLE=${SORA_CHUNKER_HANDLE:-"sorafs.sf1@1.0.0"}
SORA_PROOF_ENDPOINT=${SORA_PROOF_ENDPOINT:-""}
SORA_PROVIDER_ID=${SORA_PROVIDER_ID:-""}

if [[ -z "${SORA_PAYLOAD}" ]]; then
  echo "error: SORA_PAYLOAD must point to a file or directory" >&2
  exit 1
fi
if [[ ! "${SORA_RETENTION_EPOCH}" =~ ^[0-9]+$ || ! "${SORA_RETENTION_EPOCH}" =~ [1-9] ]]; then
  echo "error: SORA_RETENTION_EPOCH must be positive absolute Unix seconds" >&2
  exit 1
fi
if [[ -z "${TORII_URL}" ]]; then
  echo "error: TORII_URL must reference the target Torii endpoint" >&2
  exit 1
fi
if [[ -z "${SORA_NETWORK_ID:-}" ]]; then
  echo "error: SORA_NETWORK_ID must identify the target genesis header" >&2
  exit 1
fi
if [[ -z "${SORA_AUTHORITY}" || -z "${SORA_PRIVATE_KEY_FILE}" ]]; then
  echo "error: SORA_AUTHORITY and SORA_PRIVATE_KEY_FILE are required for manifest submission" >&2
  exit 1
fi

if [[ -n "${SORA_PROOF_ENDPOINT}${SORAFS_PROOF_BEARER_TOKEN:-}${SORA_PROVIDER_ID}" ]]; then
  if [[ -z "${SORA_PROOF_ENDPOINT}" || -z "${SORAFS_PROOF_BEARER_TOKEN:-}" || ! "${SORA_PROVIDER_ID}" =~ ^[0-9a-f]{64}$ ]]; then
    echo "error: proof streaming needs SORA_PROOF_ENDPOINT, SORAFS_PROOF_BEARER_TOKEN and a lowercase 32-byte hex SORA_PROVIDER_ID" >&2
    exit 1
  fi
fi

mkdir -p "${SORA_OUTPUT_DIR}"

CAR_PATH="${SORA_OUTPUT_DIR}/payload.car"
PLAN_PATH="${SORA_OUTPUT_DIR}/chunk_plan.json"
CAR_SUMMARY="${SORA_OUTPUT_DIR}/car_summary.json"
MANIFEST_PATH="${SORA_OUTPUT_DIR}/manifest.to"
MANIFEST_JSON="${SORA_OUTPUT_DIR}/manifest.json"
SUBMIT_SUMMARY="${SORA_OUTPUT_DIR}/submit_summary.json"
PROOF_STREAM_SUMMARY="${SORA_OUTPUT_DIR}/proof_stream_summary.json"
PROOF_VERIFY_SUMMARY="${SORA_OUTPUT_DIR}/proof_verify_summary.json"

echo "==> Packing CAR archive from ${SORA_PAYLOAD}"
sorafs_cli car pack \
  --input="${SORA_PAYLOAD}" \
  --chunker-handle="${SORA_CHUNKER_HANDLE}" \
  --car-out="${CAR_PATH}" \
  --plan-out="${PLAN_PATH}" \
  --summary-out="${CAR_SUMMARY}"

echo "==> Building manifest"
sorafs_cli manifest build \
  --pin-retention-epoch="${SORA_RETENTION_EPOCH}" \
  --summary="${CAR_SUMMARY}" \
  --manifest-out="${MANIFEST_PATH}" \
  --manifest-json-out="${MANIFEST_JSON}"

echo "==> Submitting manifest to Torii"
sorafs_cli manifest submit \
  --manifest="${MANIFEST_PATH}" \
  --chunk-plan="${PLAN_PATH}" \
  --torii-url="${TORII_URL}" \
  --network-id="${SORA_NETWORK_ID}" \
  --authority="${SORA_AUTHORITY}" \
  --private-key-file="${SORA_PRIVATE_KEY_FILE}" \
  --summary-out="${SUBMIT_SUMMARY}"

if [[ -n "${SORA_PROOF_ENDPOINT}" ]]; then
  echo "==> Streaming proofs from ${SORA_PROOF_ENDPOINT}"
  sorafs_cli proof stream \
    --manifest="${MANIFEST_PATH}" \
    --gateway-url="${SORA_PROOF_ENDPOINT}" \
    --provider-id-hex="${SORA_PROVIDER_ID}" \
    --samples=32 \
    --bearer-token-env=SORAFS_PROOF_BEARER_TOKEN \
    --summary-out="${PROOF_STREAM_SUMMARY}"
fi

echo "==> Verifying CAR contents locally"
sorafs_cli proof verify \
  --manifest="${MANIFEST_PATH}" \
  --car="${CAR_PATH}" \
  --chunk-plan="${PLAN_PATH}" \
  --summary-out="${PROOF_VERIFY_SUMMARY}"

echo "==> Complete. Artefacts written to ${SORA_OUTPUT_DIR}"
