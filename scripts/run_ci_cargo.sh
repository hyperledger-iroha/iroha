#!/usr/bin/env bash
# Thin GitHub Actions adapter for the authenticated external-lock corridor.
set -euo pipefail

if (($# < 2)); then
  echo "usage: $0 <evidence-label> [--target-session SHA256] [--profile | --suite four-validator-release-v1] [-- <cargo-bearing command...>]" >&2
  exit 2
fi

readonly label="$1"
if [[ ! "$label" =~ ^[a-z0-9][a-z0-9_-]*$ ]]; then
  echo "evidence label must contain only lowercase letters, digits, '_' or '-'" >&2
  exit 2
fi
shift
target_session=""
if [[ "${1:-}" == "--target-session" ]]; then
  if (($# < 3)); then
    echo "--target-session requires a lowercase SHA-256 value" >&2
    exit 2
  fi
  target_session="$2"
  shift 2
fi
profile_label=""
suite_name=""
if [[ "${1:-}" == "--profile" ]]; then
  if (($# < 3)) || [[ "$2" != "--" ]]; then
    echo "usage: $0 <evidence-label> [--target-session SHA256] --profile -- <canonical Cargo build>" >&2
    exit 2
  fi
  profile_label="$label"
  shift 2
elif [[ "${1:-}" == "--suite" ]]; then
  if (($# != 2)) || [[ "$2" != "four-validator-release-v1" ]]; then
    echo "--suite requires exactly: --suite four-validator-release-v1" >&2
    exit 2
  fi
  if [[ "$label" != "four_validator_release_v1" ]]; then
    echo "the fixed suite evidence label must be four_validator_release_v1" >&2
    exit 2
  fi
  suite_name="$2"
  shift 2
elif [[ "${1:-}" == "--" ]]; then
  if (($# < 2)); then
    echo "a Cargo-bearing command is required after --" >&2
    exit 2
  fi
  shift
else
  echo "usage: $0 <evidence-label> [--target-session SHA256] [--profile | --suite four-validator-release-v1] [-- <cargo-bearing command...>]" >&2
  exit 2
fi

if [[ -n "$profile_label" ]]; then
  if [[ -n "$target_session" ]]; then
    echo "--target-session is only valid for reusable ordinary Cargo lanes" >&2
    exit 2
  fi
else
  if [[ -z "$target_session" ]]; then
    : "${GITHUB_RUN_ID:?GITHUB_RUN_ID is required for reusable Cargo targets}"
    : "${GITHUB_RUN_ATTEMPT:?GITHUB_RUN_ATTEMPT is required for reusable Cargo targets}"
    : "${GITHUB_JOB:?GITHUB_JOB is required for reusable Cargo targets}"
    target_session="$(python3 - "$GITHUB_RUN_ID" "$GITHUB_RUN_ATTEMPT" "$GITHUB_JOB" <<'PY'
import hashlib
import re
import sys

run_id, run_attempt, job = sys.argv[1:]
if re.fullmatch(r"[1-9][0-9]{0,19}", run_id) is None:
    raise SystemExit("GITHUB_RUN_ID must be a positive bounded decimal ID")
if re.fullmatch(r"[1-9][0-9]{0,9}", run_attempt) is None:
    raise SystemExit("GITHUB_RUN_ATTEMPT must be a positive bounded decimal ID")
if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}", job) is None:
    raise SystemExit("GITHUB_JOB must be a bounded Actions job ID")
payload = b"iroha.authenticated-cargo-target-session.v1\0" + b"\0".join(
    value.encode("ascii") for value in (run_id, run_attempt, job)
)
print(hashlib.sha256(payload).hexdigest())
PY
)"
  fi
  if [[ ! "$target_session" =~ ^[0-9a-f]{64}$ ]]; then
    echo "--target-session must be a lowercase 64-character SHA-256" >&2
    exit 2
  fi
fi
: "${RUNNER_TEMP:?RUNNER_TEMP is required}"
: "${GITHUB_SHA:?GITHUB_SHA is required}"

runner_temp="$RUNNER_TEMP"
if command -v cygpath >/dev/null 2>&1; then
  runner_temp="$(env -u IROHA_CI_ARTIFACT_TOKEN cygpath -u "$runner_temp")"
fi
readonly runner_temp
readonly prepared_inputs="${runner_temp}/iroha-authenticated-cargo-inputs"
if [[ ! -d "$prepared_inputs" ]]; then
  prepare_output="$(
    python3 scripts/prepare_authenticated_cargo_inputs.py \
      --qualification ci/authenticated_cargo_lock.json \
      --output-root "$prepared_inputs"
  )"
  python3 - "$prepare_output" "$prepared_inputs" <<'PY'
import json
import pathlib
import sys
payload = json.loads(sys.argv[1])
root = pathlib.Path(sys.argv[2])
if payload.get("cargo_lock") != str(root / "Cargo.lock"):
    raise SystemExit("prepared Cargo.lock path is invalid")
if payload.get("cargo_home") != str(root / "cargo-home"):
    raise SystemExit("prepared Cargo cache path is invalid")
PY
fi
unset IROHA_CI_ARTIFACT_TOKEN
readonly IROHA_CI_CARGO_LOCK="${prepared_inputs}/Cargo.lock"
IROHA_CI_CARGO_HOME="${prepared_inputs}/cargo-home"
export IROHA_CI_CARGO_HOME
readonly evidence_dir="${runner_temp}/iroha-authenticated-cargo-evidence"
if [[ -n "$profile_label" ]]; then
  target_dir="${runner_temp}/iroha-authenticated-cargo-profile-targets/${profile_label}"
elif [[ -n "$suite_name" ]]; then
  target_dir="${runner_temp}/iroha-authenticated-four-validator-target"
else
  target_dir="${runner_temp}/iroha-authenticated-cargo-target"
fi
readonly target_dir
mkdir -p -- "$evidence_dir"
chmod 700 "$evidence_dir"
if [[ -n "$profile_label" ]]; then
  mkdir -p -- "$target_dir"
  chmod 700 "$target_dir"
fi

pass_environment=()
for name in \
  CARGO_INCREMENTAL \
  IROHA_TEST_REQUIRE_NETWORK \
  LLVM_PROFILE_FILE_NAME \
  NEXTEST_PROFILE \
  TEST_NETWORK_BIN_IROHA \
  TEST_NETWORK_BIN_IROHAD \
  TEST_NETWORK_TMP_DIR; do
  if [[ -n "${!name:-}" ]]; then
    pass_environment+=(--pass-env "$name")
  fi
done

profile_options=()
if [[ -n "$profile_label" ]]; then
  profile_options+=(--profile-label "$profile_label")
fi

runner_arguments=(
  --qualification ci/authenticated_cargo_lock.json
  --cargo-lock "$IROHA_CI_CARGO_LOCK"
  --source-commit "$GITHUB_SHA"
  --target-dir "$target_dir"
  --evidence "${evidence_dir}/${label}.json"
)
if [[ -n "$profile_label" ]]; then
  runner_arguments+=("${profile_options[@]}")
elif [[ -n "$suite_name" ]]; then
  runner_arguments+=(--target-session "$target_session" --suite "$suite_name")
else
  runner_arguments+=(--target-session "$target_session")
  if ((${#pass_environment[@]})); then
    runner_arguments+=("${pass_environment[@]}")
  fi
fi

if [[ "${RUNNER_OS:-}" == "Windows" ]]; then
  if [[ -n "$profile_label" || -n "$suite_name" ]]; then
    echo "compile-unit profiles and the four-validator suite require the Unix authenticated runner" >&2
    exit 2
  fi
  if ! command -v cygpath >/dev/null 2>&1; then
    echo "Windows authenticated Cargo lanes require cygpath" >&2
    exit 2
  fi
  readonly windows_root="$(cygpath -w "$(pwd -P)")"
  readonly windows_qualification="$(cygpath -w "$(pwd -P)/ci/authenticated_cargo_lock.json")"
  readonly windows_cargo_lock="$(cygpath -w "$IROHA_CI_CARGO_LOCK")"
  readonly windows_target_dir="$(cygpath -w "$target_dir")"
  readonly windows_evidence="$(cygpath -w "$evidence_dir/${label}.json")"
  IROHA_CI_CARGO_HOME="$(cygpath -w "$IROHA_CI_CARGO_HOME")"
  export IROHA_CI_CARGO_HOME
  windows_arguments=(
    --root "$windows_root"
    --qualification "$windows_qualification"
    --cargo-lock "$windows_cargo_lock"
    --source-commit "$GITHUB_SHA"
    --target-dir "$windows_target_dir"
    --target-session "$target_session"
    --evidence "$windows_evidence"
  )
  if ((${#pass_environment[@]})); then
    windows_arguments+=("${pass_environment[@]}")
  fi
  exec python3 scripts/run_authenticated_cargo_windows.py \
    "${windows_arguments[@]}" -- "$@"
fi
if [[ -n "$suite_name" ]]; then
  exec python3 scripts/run_authenticated_cargo.py "${runner_arguments[@]}"
fi
exec python3 scripts/run_authenticated_cargo.py "${runner_arguments[@]}" -- "$@"
