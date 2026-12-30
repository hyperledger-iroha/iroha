#!/usr/bin/env bash
set -euo pipefail

abs_path() {
  local input="$1"
  if [[ "$input" = /* ]]; then
    printf '%s\n' "$input"
  else
    local dir
    dir="$(cd "$(dirname "$input")" && pwd)"
    printf '%s/%s\n' "$dir" "$(basename "$input")"
  fi
}

abs_output_path() {
  local input="$1"
  if [[ "$input" = /* ]]; then
    printf '%s\n' "$input"
  else
    printf '%s/%s\n' "$(pwd -P)" "$input"
  fi
}

reject_symlinked_output_parent() {
  local label="$1"
  local target="$2"
  local parent
  parent="$(dirname "$target")"
  local current="/"
  local rest="${parent#/}"
  local component
  IFS='/' read -r -a components <<< "$rest"
  for component in "${components[@]}"; do
    [[ -z "$component" || "$component" == "." ]] && continue
    if [[ "$component" == ".." ]]; then
      echo "error: ${label} parent must not contain parent-directory segments" >&2
      exit 1
    fi
    if [[ "$current" == "/" ]]; then
      current="/${component}"
    else
      current="${current}/${component}"
    fi
    if [[ -L "$current" ]]; then
      echo "error: ${label} parent must not be a symlink: ${current}" >&2
      exit 1
    fi
    if [[ -e "$current" && ! -d "$current" ]]; then
      echo "error: ${label} parent component must be a directory: ${current}" >&2
      exit 1
    fi
    if [[ ! -e "$current" ]]; then
      break
    fi
  done
}

validate_output_file_path() {
  local label="$1"
  local target="$2"
  if [[ -z "$target" ]]; then
    echo "error: ${label} path must not be empty" >&2
    exit 1
  fi
  if [[ -L "$target" ]]; then
    echo "error: ${label} must not be a symlink: ${target}" >&2
    exit 1
  fi
  if [[ -e "$target" && ! -f "$target" ]]; then
    echo "error: ${label} must be a regular file path: ${target}" >&2
    exit 1
  fi
  reject_symlinked_output_parent "$label" "$target"
}

prepare_output_file_path() {
  local label="$1"
  local target="$2"
  validate_output_file_path "$label" "$target"
  mkdir -p "$(dirname "$target")"
  validate_output_file_path "$label" "$target"
}

validate_provider_spec() {
  local spec="$1"
  local name=""
  local provider_id=""
  local gateway_key=""
  local base_url=""
  local stream_token_file=""
  local pair key value
  local -a fields=()

  IFS=',' read -r -a fields <<< "$spec"
  for pair in "${fields[@]}"; do
    if [[ "$pair" != *"="* ]]; then
      echo "error: --provider entries must be comma-separated key=value pairs" >&2
      exit 1
    fi
    key="${pair%%=*}"
    value="${pair#*=}"
    case "$key" in
      name) name="$value" ;;
      provider-id) provider_id="$value" ;;
      gateway-key) gateway_key="$value" ;;
      base-url) base_url="$value" ;;
      stream-token-file) stream_token_file="$value" ;;
      privacy-url) ;;
      *)
        # Only a key is named, and only when it is spelled like one: a value may be a
        # credential, and so may a pair pasted without its key.
        if [[ ! "$key" =~ ^[[:lower:]_-]*$ ]]; then
          key="<not shown>"
        fi
        echo "error: unknown --provider key '$key'; expected name, provider-id, gateway-key, base-url, stream-token-file, privacy-url" >&2
        exit 1
        ;;
    esac
  done

  if [[ -z "$name" ]]; then
    echo "error: --provider requires name=<alias>" >&2
    exit 1
  fi
  if [[ ! "$provider_id" =~ ^[0-9A-Fa-f]{64}$ ]]; then
    echo "error: --provider provider-id must be 32-byte hex" >&2
    exit 1
  fi
  if [[ ! "$gateway_key" =~ ^[0-9A-Fa-f]{64}$ ]]; then
    echo "error: --provider requires gateway-key=<32-byte Ed25519 public key hex>" >&2
    exit 1
  fi
  if [[ "$stream_token_file" != /* ]]; then
    echo "error: --provider requires stream-token-file=<absolute path of the owner-only token file>" >&2
    exit 1
  fi
  if [[ "$base_url" != https://* ]]; then
    echo "error: --provider base-url must use https://" >&2
    exit 1
  fi
  if [[ "$base_url" == *"@"* || "$base_url" == *"?"* || "$base_url" == *"#"* ]]; then
    echo "error: --provider base-url must not contain credentials, a query, or a fragment" >&2
    exit 1
  fi
  local authority_and_path="${base_url#https://}"
  if [[ -z "$authority_and_path" ]]; then
    echo "error: --provider base-url must include a host" >&2
    exit 1
  fi
  if [[ "$authority_and_path" == */* && "${authority_and_path#*/}" != "" ]]; then
    echo "error: --provider base-url must use the root path" >&2
    exit 1
  fi
}

usage() {
  cat <<'USAGE'
sorafs_direct_mode_smoke.sh [--plan PATH] [--manifest-id HEX] --provider name=ALIAS,provider-id=HEX,gateway-key=HEX,base-url=HTTPS_URL,stream-token-file=PATH [...]

Runs a direct-mode fetch against Torii gateways using `sorafs_cli fetch`. The helper wires the
direct-mode orchestrator policy JSON, captures the summary, and ensures scoreboard persistence for
rollout evidence. Parameters can be supplied via CLI flags or a key=value config file; flags take
precedence.

Required:
  --plan PATH                     Chunk plan JSON consumed by sorafs_cli fetch.
  --manifest-id HEX               32-byte manifest hash in lowercase hex.
  --provider SPEC                 Provider advert (may be repeated). Format:
                                  name=ALIAS,provider-id=HEX,gateway-key=HEX,base-url=HTTPS_URL,stream-token-file=PATH
                                  PATH is the absolute path, without a comma, of a file only its
                                  owner can access (mode 0600) holding the base64 stream token as
                                  one line. The token itself is never an argument or a config value.

Optional:
  --config PATH                   Config file with key=value entries (plan, manifest_id, provider,
                                  policy, output, summary, workspace, cli).
  --policy PATH                   Orchestrator policy JSON (defaults to fixtures/documentation/...).
  --output PATH                   Output payload path (default: <workspace>/artifacts/sorafs_direct_mode/payload.bin).
  --summary PATH                  JSON summary path (default: alongside output).
  --adoption-report PATH          Adoption report path (default: alongside summary).
  --min-providers N               Require at least N eligible providers when running the adoption gate (default: provider count).
  --require-telemetry             Fail the adoption gate when telemetry metadata is missing.
  --skip-adoption-check           Skip the adoption gate only when
                                  SORAFS_DIRECT_MODE_ALLOW_ADOPTION_SKIP=local-diagnostic.
  --workspace PATH                Repository root (default: current directory).
  --cli PATH                      Explicit sorafs_cli binary to use.
  --help                          Show this help message.

Config file format:
  plan=relative/or/absolute/path.json
  manifest_id=hexstring
  provider=name=...,provider-id=...,gateway-key=...,base-url=https://gateway.example/,stream-token-file=/absolute/path
  policy=fixtures/documentation/sorafs_direct_mode_policy.json
  output=artifacts/sorafs_direct_mode/payload.bin
  summary=artifacts/sorafs_direct_mode/fetch_summary.json
  workspace=/path/to/repo
  cli=/path/to/sorafs_cli

Lines starting with `#` are ignored.
USAGE
}

if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
  usage
  exit 0
fi

workspace=""
config_path=""
plan_path=""
manifest_id=""
policy_path=""
output_path=""
summary_path=""
adoption_report_path=""
cli_path=""
min_providers_override=""
require_telemetry=0
skip_adoption_check=0

declare -a providers_cli=()
declare -a providers_config=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config)
      [[ $# -lt 2 ]] && { echo "error: --config requires a path" >&2; exit 1; }
      config_path="$(abs_path "$2")"
      shift 2
      ;;
    --workspace)
      [[ $# -lt 2 ]] && { echo "error: --workspace requires a path" >&2; exit 1; }
      workspace="$2"
      shift 2
      ;;
    --plan)
      [[ $# -lt 2 ]] && { echo "error: --plan requires a path" >&2; exit 1; }
      plan_path="$2"
      shift 2
      ;;
    --manifest-id)
      [[ $# -lt 2 ]] && { echo "error: --manifest-id requires a value" >&2; exit 1; }
      manifest_id="$2"
      shift 2
      ;;
    --policy)
      [[ $# -lt 2 ]] && { echo "error: --policy requires a path" >&2; exit 1; }
      policy_path="$2"
      shift 2
      ;;
    --output)
      [[ $# -lt 2 ]] && { echo "error: --output requires a path" >&2; exit 1; }
      output_path="$2"
      shift 2
      ;;
    --summary)
      [[ $# -lt 2 ]] && { echo "error: --summary requires a path" >&2; exit 1; }
      summary_path="$2"
      shift 2
      ;;
    --adoption-report)
      [[ $# -lt 2 ]] && { echo "error: --adoption-report requires a path" >&2; exit 1; }
      adoption_report_path="$2"
      shift 2
      ;;
    --min-providers)
      [[ $# -lt 2 ]] && { echo "error: --min-providers requires a value" >&2; exit 1; }
      min_providers_override="$2"
      shift 2
      ;;
    --require-telemetry)
      require_telemetry=1
      shift
      ;;
    --skip-adoption-check)
      skip_adoption_check=1
      shift
      ;;
    --cli)
      [[ $# -lt 2 ]] && { echo "error: --cli requires a path" >&2; exit 1; }
      cli_path="$2"
      shift 2
      ;;
    --provider)
      [[ $# -lt 2 ]] && { echo "error: --provider requires a spec" >&2; exit 1; }
      providers_cli+=("$2")
      shift 2
      ;;
    --provider=*)
      providers_cli+=("${1#*=}")
      shift
      ;;
    --plan=*|--manifest-id=*|--policy=*|--output=*|--summary=*|--workspace=*|--cli=*|--adoption-report=*|--min-providers=*)
      value="${1#*=}"
      case "$1" in
        --plan=*) plan_path="$value" ;;
        --manifest-id=*) manifest_id="$value" ;;
        --policy=*) policy_path="$value" ;;
        --output=*) output_path="$value" ;;
        --summary=*) summary_path="$value" ;;
        --adoption-report=*) adoption_report_path="$value" ;;
        --min-providers=*) min_providers_override="$value" ;;
        --workspace=*) workspace="$value" ;;
        --cli=*) cli_path="$value" ;;
      esac
      shift
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      usage
      exit 1
      ;;
  esac
done

if [[ -n "$config_path" ]]; then
  if [[ ! -f "$config_path" ]]; then
    echo "error: config file not found at ${config_path}" >&2
    exit 1
  fi
  while IFS= read -r raw_line || [[ -n "$raw_line" ]]; do
    line="${raw_line%%#*}"
    line="${line%$'\r'}"
    if [[ -z "$line" ]]; then
      continue
    fi
    if [[ "$line" != *"="* ]]; then
      continue
    fi
    key="${line%%=*}"
    value="${line#*=}"
    case "$key" in
      plan) [[ -z "$plan_path" ]] && plan_path="$value" ;;
      manifest_id) [[ -z "$manifest_id" ]] && manifest_id="$value" ;;
      policy) [[ -z "$policy_path" ]] && policy_path="$value" ;;
      provider) providers_config+=("$value") ;;
      output) [[ -z "$output_path" ]] && output_path="$value" ;;
      summary) [[ -z "$summary_path" ]] && summary_path="$value" ;;
      workspace) [[ -z "$workspace" ]] && workspace="$value" ;;
      cli) [[ -z "$cli_path" ]] && cli_path="$value" ;;
      *)
        echo "warning: unknown config key '${key}' in ${config_path}" >&2
        ;;
    esac
  done < "$config_path"
fi

workspace="${workspace:-.}"
workspace="$(abs_path "$workspace")"

if [[ -z "$plan_path" ]]; then
  echo "error: --plan is required (provide via flag or config)" >&2
  exit 1
fi
plan_path="$(abs_path "$plan_path")"
if [[ ! -f "$plan_path" ]]; then
  echo "error: plan JSON not found at ${plan_path}" >&2
  exit 1
fi

if [[ -z "$manifest_id" ]]; then
  echo "error: --manifest-id is required" >&2
  exit 1
fi
manifest_id="$(echo "$manifest_id" | tr 'A-Z' 'a-z')"
if [[ ! "$manifest_id" =~ ^[0-9a-f]{64}$ ]]; then
  echo "error: manifest id must be 64 hex characters" >&2
  exit 1
fi

policy_path="${policy_path:-${workspace}/fixtures/documentation/sorafs_direct_mode_policy.json}"
policy_path="$(abs_path "$policy_path")"
if [[ ! -f "$policy_path" ]]; then
  echo "error: orchestrator policy JSON not found at ${policy_path}" >&2
  exit 1
fi

providers=()
if (( ${#providers_config[@]} )); then
  providers+=("${providers_config[@]}")
fi
if (( ${#providers_cli[@]} )); then
  providers+=("${providers_cli[@]}")
fi
if [[ "${#providers[@]}" -eq 0 ]]; then
  echo "error: at least one --provider specification is required" >&2
  exit 1
fi
for provider in "${providers[@]}"; do
  validate_provider_spec "$provider"
done
if [[ -n "$min_providers_override" ]]; then
  if [[ ! "$min_providers_override" =~ ^[0-9]+$ || "$min_providers_override" -lt 1 ]]; then
    echo "error: --min-providers must be a positive integer" >&2
    exit 1
  fi
fi
if [[ ${skip_adoption_check} -eq 1 && "${SORAFS_DIRECT_MODE_ALLOW_ADOPTION_SKIP:-}" != "local-diagnostic" ]]; then
  echo "error: --skip-adoption-check requires SORAFS_DIRECT_MODE_ALLOW_ADOPTION_SKIP=local-diagnostic" >&2
  exit 1
fi

declare -a ADOPTION_FLAGS=()
if [[ ${skip_adoption_check} -eq 0 && -n "${XTASK_SORAFS_ADOPTION_FLAGS:-}" ]]; then
  if ! command -v python3 >/dev/null 2>&1; then
    echo "error: python3 is required to parse XTASK_SORAFS_ADOPTION_FLAGS" >&2
    exit 1
  fi
  while IFS= read -r flag; do
    if [[ -n "$flag" ]]; then
      ADOPTION_FLAGS+=("$flag")
    fi
  done < <(
    XTASK_SORAFS_ADOPTION_FLAGS_INPUT="${XTASK_SORAFS_ADOPTION_FLAGS}" python3 <<'PY'
import os
import shlex

flags = os.environ.get("XTASK_SORAFS_ADOPTION_FLAGS_INPUT", "")
try:
    parts = shlex.split(flags)
except ValueError as exc:
    raise SystemExit(f"error: failed to parse XTASK_SORAFS_ADOPTION_FLAGS: {exc}") from exc
for part in parts:
    print(part)
PY
  )
fi
relaxing_adoption_override=0
if (( ${#ADOPTION_FLAGS[@]} )); then
  for flag in "${ADOPTION_FLAGS[@]}"; do
    case "$flag" in
      --allow-single-source|--allow-zero-weight)
        relaxing_adoption_override=1
        ;;
    esac
  done
fi
if [[ ${relaxing_adoption_override} -eq 1 ]]; then
  if [[ -z "${SORAFS_ADOPTION_OVERRIDE_ID:-}" ]]; then
    echo "error: relaxing XTASK_SORAFS_ADOPTION_FLAGS require SORAFS_ADOPTION_OVERRIDE_ID" >&2
    exit 1
  fi
  if [[ ! "${SORAFS_ADOPTION_OVERRIDE_ID}" =~ ^[A-Za-z0-9][A-Za-z0-9._:@+-]{2,127}$ ]]; then
    echo "error: SORAFS_ADOPTION_OVERRIDE_ID must be 3-128 characters of [A-Za-z0-9._:@+-] and start with alphanumeric" >&2
    exit 1
  fi
  adoption_override_flag_present=0
  for flag in "${ADOPTION_FLAGS[@]}"; do
    if [[ "$flag" == "--adoption-override-id" || "$flag" == "--override-id" ]]; then
      adoption_override_flag_present=1
      break
    fi
  done
  if [[ ${adoption_override_flag_present} -eq 0 ]]; then
    ADOPTION_FLAGS+=("--adoption-override-id" "${SORAFS_ADOPTION_OVERRIDE_ID}")
  fi
fi

if [[ -z "$output_path" ]]; then
  output_path="${workspace}/artifacts/sorafs_direct_mode/payload.bin"
fi
output_path="$(abs_output_path "$output_path")"
if [[ -z "$summary_path" ]]; then
  summary_path="$(dirname "$output_path")/fetch_summary.json"
else
  summary_path="$(abs_output_path "$summary_path")"
fi
if [[ -n "$adoption_report_path" ]] ; then
  adoption_report_path="$(abs_output_path "$adoption_report_path")"
elif [[ ${skip_adoption_check} -eq 0 ]]; then
  adoption_report_path="$(dirname "$summary_path")/adoption_report.json"
fi
prepare_output_file_path "payload output" "$output_path"
prepare_output_file_path "summary JSON report" "$summary_path"
if [[ -n "$adoption_report_path" ]] ; then
  prepare_output_file_path "adoption report" "$adoption_report_path"
fi

persist_path=""
if command -v python3 >/dev/null 2>&1; then
  persist_path="$(python3 - "$policy_path" <<'PY'
import json
import os
import stat
import sys

path = sys.argv[1]

def read_open_flags() -> int:
    return os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)

try:
    if os.path.islink(path):
        raise OSError("policy path must not be a symlink")
    path_stat = os.lstat(path)
    if not stat.S_ISREG(path_stat.st_mode):
        raise OSError("policy path must be a regular file")
    fd = os.open(path, read_open_flags())
    try:
        descriptor_stat = os.fstat(fd)
        if not stat.S_ISREG(descriptor_stat.st_mode):
            raise OSError("policy path must be a regular file")
        with os.fdopen(fd, "r", encoding="utf-8") as fh:
            fd = -1
            data = json.load(fh)
    finally:
        if fd >= 0:
            os.close(fd)
    persist = data.get("scoreboard", {}).get("persist_path")
    if isinstance(persist, str) and persist.strip():
        print(persist.strip())
except Exception:
    pass
PY
)"
fi

if [[ -n "$persist_path" ]]; then
  if [[ "$persist_path" != /* ]]; then
    persist_path="${workspace}/${persist_path}"
  fi
  persist_path="$(abs_output_path "$persist_path")"
  prepare_output_file_path "scoreboard output" "$persist_path"
fi

if [[ -n "$cli_path" ]]; then
  cli_bin="$(abs_path "$cli_path")"
else
  if command -v sorafs_cli >/dev/null 2>&1; then
    cli_bin="$(command -v sorafs_cli)"
  else
    cli_bin="${workspace}/target/release/sorafs_cli"
    if [[ ! -x "$cli_bin" ]]; then
      echo "Building sorafs_cli (release)..."
      (cd "$workspace" && cargo build -p sorafs_orchestrator --bin sorafs_cli --release)
    fi
  fi
fi

if [[ ! -x "$cli_bin" ]]; then
  echo "error: sorafs_cli binary not executable at ${cli_bin}" >&2
  exit 1
fi

echo "==> Running direct-mode smoke fetch"
echo " workspace: ${workspace}"
echo " plan:      ${plan_path}"
echo " manifest:  ${manifest_id}"
echo " policy:    ${policy_path}"
for provider in "${providers[@]}"; do
  # A specification names the token file and holds no credential.
  echo " provider:  ${provider}"
done
echo " output:    ${output_path}"
echo " summary:   ${summary_path}"
if [[ -n "$persist_path" ]]; then
  echo " scoreboard:${persist_path}"
fi

cmd=("$cli_bin" fetch "--plan=${plan_path}" "--manifest-id=${manifest_id}" "--orchestrator-config=${policy_path}" "--json-out=${summary_path}" "--output=${output_path}")
for provider in "${providers[@]}"; do
  cmd+=("--provider=${provider}")
done

(
  cd "${workspace}"
  "${cmd[@]}"
)

echo "==> Smoke fetch complete"
echo "Summary saved to ${summary_path}"
if [[ -n "$persist_path" ]]; then
  if [[ ! -f "$persist_path" ]]; then
    echo "warning: orchestrator persisted scoreboard not found at ${persist_path}" >&2
  else
    echo "Scoreboard snapshot stored at ${persist_path}"
  fi
fi
echo "Payload written to ${output_path}"

if [[ ${skip_adoption_check} -eq 0 ]]; then
  if [[ -z "$persist_path" ]]; then
    echo "error: adoption check enabled but the orchestrator policy omitted scoreboard.persist_path" >&2
    exit 1
  fi
  if [[ ! -s "$persist_path" ]]; then
    echo "error: expected scoreboard at ${persist_path} before running adoption gate" >&2
    exit 1
  fi
  if [[ ! -s "$summary_path" ]]; then
    echo "error: summary JSON at ${summary_path} is missing or empty" >&2
    exit 1
  fi
  min_providers_effective="$min_providers_override"
  if [[ -z "$min_providers_effective" ]]; then
    min_providers_effective="${#providers[@]}"
  fi
  if [[ -z "$min_providers_effective" || "$min_providers_effective" -lt 1 ]]; then
  min_providers_effective=1
  fi
  echo "Running cargo xtask sorafs-adoption-check (min providers: ${min_providers_effective})"
  if [[ ${require_telemetry} -eq 1 ]]; then
    needs_flag=1
    if (( ${#ADOPTION_FLAGS[@]} )); then
      for flag in "${ADOPTION_FLAGS[@]}"; do
        if [[ "$flag" == "--require-telemetry" ]]; then
          needs_flag=0
          break
        fi
      done
    fi
    if [[ ${needs_flag} -eq 1 ]]; then
      ADOPTION_FLAGS+=("--require-telemetry")
    fi
  fi
  needs_direct_only=1
  if (( ${#ADOPTION_FLAGS[@]} )); then
    for flag in "${ADOPTION_FLAGS[@]}"; do
      if [[ "$flag" == "--require-direct-only" ]]; then
        needs_direct_only=0
        break
      fi
    done
  fi
  if [[ ${needs_direct_only} -eq 1 ]]; then
    ADOPTION_FLAGS+=("--require-direct-only")
  fi
  adoption_cmd=(
    cargo xtask sorafs-adoption-check
    --scoreboard "${persist_path}"
    --summary "${summary_path}"
    --min-providers "${min_providers_effective}"
    --require-metadata
    --report "${adoption_report_path}"
  )
  if (( ${#ADOPTION_FLAGS[@]} )); then
    adoption_cmd+=("${ADOPTION_FLAGS[@]}")
  fi
  (
    cd "${workspace}"
    "${adoption_cmd[@]}"
  )
  if [[ ! -s "$adoption_report_path" ]]; then
    echo "error: adoption report not written to ${adoption_report_path}" >&2
    exit 1
  fi
  echo "Adoption report stored at ${adoption_report_path}"
else
  echo "Skipping adoption check (per --skip-adoption-check)"
fi
