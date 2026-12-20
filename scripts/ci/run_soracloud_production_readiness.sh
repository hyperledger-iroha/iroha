#!/usr/bin/env bash

set -uo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
HOST_OS="$(uname -s)" || exit 1
PROFILE="focused"
OUT_DIR="${ROOT_DIR}/dist/soracloud-production-readiness-$(date -u +%Y%m%dT%H%M%SZ)"
PREPARE_PORTABLE="auto"
SKIP_PORTABLE=0
SKIP_INTEGRATION=0
OBSERVABILITY_EVIDENCE=""
STEP_TIMEOUT_SECONDS="${SORACLOUD_READINESS_STEP_TIMEOUT_SECONDS:-7200}"
CARGO_TARGET_DIR_OVERRIDE="${SORACLOUD_READINESS_CARGO_TARGET_DIR:-}"
ISOLATE_CARGO_TARGET=0

usage() {
  cat <<'USAGE' >&2
Usage: scripts/ci/run_soracloud_production_readiness.sh [options]

Options:
  --profile focused|full|load       focused runs crate-local gates; full adds portable and multi-peer live flows; load runs route + multi-peer load gates
  --out DIR                         report output directory (default: dist/soracloud-production-readiness-<timestamp>)
  --step-timeout-seconds SECONDS    timeout each gate after SECONDS (default: 7200; use 0 to disable)
  --cargo-target-dir DIR            run Cargo gates with this CARGO_TARGET_DIR
  --isolate-cargo-target            run Cargo gates under OUT_DIR/cargo-target to avoid workspace lock contention
  --prepare-portable-assets         prepare verified Debian genericcloud assets when portable env vars are missing
  --no-prepare-portable-assets      require caller-provided IROHA_INROU_PORTABLE_* asset paths
  --skip-portable                   skip PortableVm QEMU smoke even in full profile
  --skip-integration                skip multi-peer integration tests
  --observability-evidence PATH     validate production metrics/status/alert/dashboard evidence in full/load profile
  -h, --help                        show this help
USAGE
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --profile)
      [ "$#" -ge 2 ] || { echo "ERROR: --profile requires a value" >&2; exit 2; }
      PROFILE="$2"
      shift 2
      ;;
    --out)
      [ "$#" -ge 2 ] || { echo "ERROR: --out requires a directory" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    --step-timeout-seconds)
      [ "$#" -ge 2 ] || { echo "ERROR: --step-timeout-seconds requires a value" >&2; exit 2; }
      STEP_TIMEOUT_SECONDS="$2"
      shift 2
      ;;
    --cargo-target-dir)
      [ "$#" -ge 2 ] || { echo "ERROR: --cargo-target-dir requires a directory" >&2; exit 2; }
      CARGO_TARGET_DIR_OVERRIDE="$2"
      shift 2
      ;;
    --isolate-cargo-target)
      ISOLATE_CARGO_TARGET=1
      shift
      ;;
    --prepare-portable-assets)
      PREPARE_PORTABLE=1
      shift
      ;;
    --no-prepare-portable-assets)
      PREPARE_PORTABLE=0
      shift
      ;;
    --skip-portable)
      SKIP_PORTABLE=1
      shift
      ;;
    --skip-integration)
      SKIP_INTEGRATION=1
      shift
      ;;
    --observability-evidence)
      [ "$#" -ge 2 ] || { echo "ERROR: --observability-evidence requires a path" >&2; exit 2; }
      OBSERVABILITY_EVIDENCE="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: unknown option: $1" >&2
      usage
      exit 2
      ;;
  esac
done

case "$PROFILE" in
  focused|full|load) ;;
  *)
    echo "ERROR: unknown profile: $PROFILE" >&2
    usage
    exit 2
    ;;
esac

case "$STEP_TIMEOUT_SECONDS" in
  ''|*[!0-9]*)
    echo "ERROR: --step-timeout-seconds must be a non-negative integer" >&2
    exit 2
    ;;
esac

# Keep every log and report relative to the caller, even when a step changes directory.
mkdir -p "$OUT_DIR/logs" || exit 1
OUT_DIR="$(cd "$OUT_DIR" && pwd)" || exit 1

if [ "$ISOLATE_CARGO_TARGET" -eq 1 ] && [ -z "$CARGO_TARGET_DIR_OVERRIDE" ]; then
  CARGO_TARGET_DIR_OVERRIDE="${OUT_DIR}/cargo-target"
fi
if [ -n "$CARGO_TARGET_DIR_OVERRIDE" ]; then
  mkdir -p "$CARGO_TARGET_DIR_OVERRIDE" || exit 1
  CARGO_TARGET_DIR_OVERRIDE="$(cd "$CARGO_TARGET_DIR_OVERRIDE" && pwd)" || exit 1
  export CARGO_TARGET_DIR="$CARGO_TARGET_DIR_OVERRIDE"
fi

REPORT="${OUT_DIR}/soracloud_production_readiness.md"
TSV="${OUT_DIR}/soracloud_production_readiness.tsv"
: > "$REPORT" || exit 1
printf "step\tstatus\tduration_seconds\tlog\n" > "$TSV" || exit 1

cat > "$REPORT" <<EOF
# Soracloud Production Readiness

- Profile: \`${PROFILE}\`
- Started: \`$(date -u +%Y-%m-%dT%H:%M:%SZ)\`
- Workspace: \`${ROOT_DIR}\`
- Step timeout seconds: \`${STEP_TIMEOUT_SECONDS}\`
- Cargo target dir: \`${CARGO_TARGET_DIR:-workspace default}\`
- Observability evidence: \`${OBSERVABILITY_EVIDENCE:-not provided}\`

EOF

FAILED=0
BLOCKED=0
STEP_INDEX=0
OPEN_BLOCKERS=()

slugify() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-//; s/-$//'
}

shell_quote() {
  printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\"'\"'/g")"
}

quote_input_path() {
  case "$1" in
    ''|/*) shell_quote "$1" ;;
    *) shell_quote "$PWD/$1" ;;
  esac
}

record_step() {
  local label="$1"
  local status="$2"
  local duration="$3"
  local log_path="$4"
  printf "%s\t%s\t%s\t%s\n" "$label" "$status" "$duration" "$log_path" >> "$TSV" || exit 1
  {
    printf "## %s\n\n" "$label"
    printf '%s\n' "- Status: \`${status}\`"
    printf '%s\n' "- Duration: \`${duration}s\`"
    printf '%s\n\n' "- Log: \`${log_path}\`"
  } >> "$REPORT" || exit 1
}

run_command_with_timeout() {
  local timeout_seconds="$1"
  local command="$2"
  if [ "$timeout_seconds" -eq 0 ]; then
    bash -lc "$command"
    return $?
  fi
  python3 - "$timeout_seconds" "$command" <<'PY'
import os
import signal
import subprocess
import sys

timeout_seconds = int(sys.argv[1])
command = sys.argv[2]
process = subprocess.Popen(["bash", "-lc", command], start_new_session=True)

try:
    raise SystemExit(process.wait(timeout=timeout_seconds))
except subprocess.TimeoutExpired:
    print(
        f"ERROR: step timed out after {timeout_seconds}s; terminating child process group",
        file=sys.stderr,
    )
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()
    raise SystemExit(124)
PY
}

run_step() {
  local label="$1"
  local command="$2"
  STEP_INDEX=$((STEP_INDEX + 1))
  local slug
  slug="$(slugify "$label")"
  local log_path
  printf -v log_path '%s/logs/%02d-%s.log' "$OUT_DIR" "$STEP_INDEX" "$slug"
  local start
  start="$(date -u +%s)"
  {
    printf '+ %s\n' "$command"
    printf '\n'
    (cd "$ROOT_DIR" && run_command_with_timeout "$STEP_TIMEOUT_SECONDS" "$command")
  } >"$log_path" 2>&1
  local status=$?
  local end
  end="$(date -u +%s)"
  local duration=$((end - start))
  if [ "$status" -eq 0 ]; then
    record_step "$label" "pass" "$duration" "$log_path"
  else
    FAILED=1
    record_step "$label" "fail(${status})" "$duration" "$log_path"
  fi
}

skip_step() {
  local label="$1"
  local reason="$2"
  STEP_INDEX=$((STEP_INDEX + 1))
  local slug
  slug="$(slugify "$label")"
  local log_path
  printf -v log_path '%s/logs/%02d-%s.log' "$OUT_DIR" "$STEP_INDEX" "$slug"
  printf '%s\n' "$reason" > "$log_path"
  record_step "$label" "skipped" "0" "$log_path"
}

block_step() {
  local label="$1"
  local reason="$2"
  STEP_INDEX=$((STEP_INDEX + 1))
  local slug
  slug="$(slugify "$label")"
  local log_path
  printf -v log_path '%s/logs/%02d-%s.log' "$OUT_DIR" "$STEP_INDEX" "$slug"
  printf '%s\n' "$reason" > "$log_path"
  BLOCKED=1
  OPEN_BLOCKERS+=("${label}: ${reason}")
  record_step "$label" "blocked" "0" "$log_path"
}

portable_assets_present() {
  [ -f "${IROHA_INROU_PORTABLE_KERNEL_IMAGE:-}" ] &&
    [ -f "${IROHA_INROU_PORTABLE_ROOTFS_IMAGE:-}" ] &&
    { [ -z "${IROHA_INROU_PORTABLE_INITRD_IMAGE:-}" ] || [ -f "${IROHA_INROU_PORTABLE_INITRD_IMAGE}" ]; }
}

maybe_prepare_portable_assets() {
  if portable_assets_present; then
    return 0
  fi
  if [ "$PREPARE_PORTABLE" = "1" ] || { [ "$PREPARE_PORTABLE" = "auto" ] && [ "$PROFILE" = "full" ]; }; then
    local env_log="${OUT_DIR}/logs/portable-assets-env.log"
    if (cd "$ROOT_DIR" && python3 scripts/ci/prepare_inrou_portable_guest_assets.py --print-env) >"$env_log" 2>&1; then
      # shellcheck disable=SC1090
      source "$env_log"
      record_step "prepare portable guest assets" "pass" "0" "$env_log"
      return 0
    fi
    FAILED=1
    record_step "prepare portable guest assets" "fail" "0" "$env_log"
    return 1
  fi
  return 1
}

run_focused_gates() {
  run_step "config production posture" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_config --lib -- soracloud_runtime_"
  run_step "config fixture posture" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_config --test iroha_config_integration -- fixtures::"
  run_step "torii signed mutation route pressure" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_torii --lib --features app_api,telemetry -- soracloud_signed_mutation_"
  run_step "torii public runtime route pressure" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_torii --lib --features app_api,telemetry -- \
        soracloud_public_runtime_rate_and_inflight_limits_fail_closed"
  run_step "runtime implementation hard cut" \
    "test ! -e crates/irohad/src/soracloud_runtime_stub.rs && {
       rg --no-config -n 'soracloud_runtime_stub|stub_runtime_' crates/irohad/src crates/irohad/Cargo.toml
       test \$? -eq 1
     }"
  run_step "runtime manager posture" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- manager_config_"
  run_step "full-term cost and replica egress allocation" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_data_model --lib -- hosted_minimum_prepaid \
        lease_slot_windows_partition revision_rollover reporting_rollover"
  run_step "service grants, quota and restoration" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_core --lib -- \
        initial_executor_soracloud_service_grant initial_executor_soracloud_release_scope \
        initial_executor_soracloud_lease_usage service_lease_usage_is_reporter_scoped \
        service_runtime_mutations_require_exact_validator_placement soracloud_service_lease_replay_tests \
        terminal_usage_ inrou_runtime_restore_requires_an_open_reporter inrou_restore_ inrou_reserved_slots \
        inrou_revision_reporter_capacity inrou_rollover_ replay_rollover_ atomic_inrou_upgrade \
        service_upgrade_restores_admission_time model_weight_consumption_restores \
        rollback_soracloud_model_weight_updates soracloud_uploaded_model_finalize_uses wallet_approval_rechecks_rebound \
        record_agent_autonomy_execution_is_exactly_once_and_audited inrou_heartbeat_skips inrou_routing_index"
  run_step "ordered writes and exact revision ingress" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_torii --lib --features app_api,telemetry -- \
        soracloud_public_ordered_mailbox soracloud_public_split_app hosted_http_ \
        hosted_http_readiness_and_ingress_ignore_delayed_health_after_rollback control_plane_snapshot_"
  run_step "private preseed protocol and durable admission" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p sorafs_manifest -p sorafs_node --lib -- operator_preseed"
  run_step "offline bootstrap and helper verification" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p sorafs_node --bin sorafs-node --test pin_workflows -- preseed"
  run_step "CLI and SoraFS preseed interoperability" \
    "python3 scripts/ci/run_soracloud_test_gate.py --preseed-interop"
  run_step "rolling publication and readiness" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_cli_lib --lib -- availability_tests \
        availability_projects_competing_leases app_preseed_counts_all_inrou_slots inrou_lease_projection \
        rolling_preseed live_store_pins inrou_preseed_drop_cleanup_is_bounded \
        inrou_preseed_cleanup_kills_descendant_after_group_leader_exit generated_inrou_terms \
        wait_ignores_previous_healthy wait_has_a_finite_deadline inrou_upgrade_budget inrou_readiness \
        app_release_runs_build_and_then_deploys_split_app"
  run_step "worker custody, lease disks and terminal usage" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- live_preseed inrou_v1_hosted_capacity \
        inrou_lease_storage_refuses_to_shadow_revision_private_disks \
        build_inrou_user_data_never_formats_existing_portable_block_mounts \
        build_inrou_user_data_projects_isolated_portable_block_mounts portable_smoke_operator_preseed_artifact \
        portable_smoke_application_bundle_excludes_guest_artifacts \
        ensure_inrou_portable_root_disk_is_a_standalone_authenticated_copy \
        inrou_host_command_capture_caps_output_and_enforces_deadline inrou_handoff_ reporter_target_epoch_ \
        inrou_unmarked_lease_disks inrou_lease_disk_format_requires_this_boot portable_vm_qemu_args_attach_seed \
        ensure_inrou_portable_lease_disks inrou_failed_preflight inrou_lease_disk_binding \
        hosted_http_readiness_requires_guest inrou_bridge_caps_unconfirmed inrou_bridge_splits_remaining \
        inrou_restart_reserves_uncommitted inrou_hosts_at_different_committed_heights inrou_slot_waits_for_a_foreign \
        inrou_placement_reconcile_accepts_inactive inrou_stale_application_preseed inrou_hydration_retry \
        fenced_inrou_restart submit_http_service_runtime_state_retries durable_inrou_egress"
  if [ "$HOST_OS" = Linux ]; then
    run_step "Linux worker launch and network isolation" \
      "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- \
        inrou_stock_self_exec_custody_predicate_is_exact inrou_external_test_wrapper_cannot_arm_stock_self_exec \
        bubblewrap_surface_unshares_every_mandatory_namespace private_network_table_accepts_only_loopback \
        launch_barrier_refuses_release_before_child_spawn anonymous_launch_barrier_requires_exact_gate_and_ack_tokens \
        inrou_owner_firewall_setup_drains_preexisting_public_connections"
  else
    skip_step "Linux worker launch and network isolation" "These component tests compile only on Linux."
  fi
}

run_portable_gate() {
  if [ "$SKIP_PORTABLE" -eq 1 ]; then
    block_step "portable inrou smoke" "--skip-portable was set; full production readiness requires the PortableVm QEMU smoke gate."
    return
  fi
  if [ "$HOST_OS" != Linux ]; then
    block_step "portable inrou smoke" "The guest boot requires a Linux/KVM supervisor. Disk checks alone cannot qualify the guest."
    return
  fi
  if maybe_prepare_portable_assets; then
    run_step "portable inrou smoke" \
      "env IROHA_INROU_PORTABLE_KERNEL_IMAGE=$(quote_input_path "$IROHA_INROU_PORTABLE_KERNEL_IMAGE") \
        IROHA_INROU_PORTABLE_ROOTFS_IMAGE=$(quote_input_path "$IROHA_INROU_PORTABLE_ROOTFS_IMAGE") \
        IROHA_INROU_PORTABLE_INITRD_IMAGE=$(quote_input_path "${IROHA_INROU_PORTABLE_INITRD_IMAGE:-}") \
        python3 scripts/ci/run_soracloud_test_gate.py --portable-smoke"
  else
    block_step "portable inrou smoke" "Portable guest assets are missing; run scripts/ci/prepare_inrou_portable_guest_assets.py --print-env or pass --prepare-portable-assets."
  fi
}

run_integration_load_gates() {
  if [ "$SKIP_INTEGRATION" -eq 1 ]; then
    block_step "multi-peer soracloud integration load" "--skip-integration was set; full/load readiness requires live multi-peer Soracloud gates."
    return
  fi
  run_step "multi-peer soracloud status control plane" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- iroha_cli::soracloud_status_uses_live_torii_control_plane"
  run_step "multi-peer soracloud mutation rollout" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- iroha_cli::soracloud_mutations_use_live_torii_control_plane"
  run_step "multi-peer soracloud training model lifecycle" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- \
        iroha_cli::soracloud_training_and_model_weight_lifecycle_use_live_torii_control_plane"
  run_step "multi-peer soracloud hf shared lease proration" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- \
        iroha_cli::soracloud_hf_shared_lease_prorates_refunds_across_multiple_accounts"
}

run_observability_gate() {
  if [ -z "$OBSERVABILITY_EVIDENCE" ]; then
    block_step "production observability evidence" "No --observability-evidence was provided; public rollout readiness requires operator evidence for Soracloud metrics, status fields, alerts, and dashboards."
    return
  fi
  run_step "production observability evidence" \
    "python3 scripts/ci/check_soracloud_observability_evidence.py --evidence $(quote_input_path "$OBSERVABILITY_EVIDENCE")"
}

run_focused_gates

case "$PROFILE" in
  focused)
    ;;
  full)
    run_portable_gate
    run_integration_load_gates
    run_observability_gate
    ;;
  load)
    run_integration_load_gates
    run_observability_gate
    ;;
esac

{
  printf "## Summary\n\n"
  if [ "$FAILED" -eq 0 ] && [ "$BLOCKED" -eq 0 ]; then
    printf "Local Soracloud/Inrou readiness profile \`%s\` passed.\n" "$PROFILE"
  elif [ "$FAILED" -eq 0 ]; then
    printf "All runnable Soracloud readiness gates passed for profile \`%s\`, but production readiness is blocked by missing required gates.\n" "$PROFILE"
  else
    printf "One or more Soracloud production readiness gates failed for profile \`%s\`. Inspect the logs above.\n" "$PROFILE"
  fi
  printf "\nNative Linux/KVM four-peer qualification and public Taira cutover are separate evidence gates; this local runner does not execute or satisfy them.\n"
  if [ "$BLOCKED" -ne 0 ]; then
    printf "\n### Open Blockers\n\n"
    for blocker in "${OPEN_BLOCKERS[@]}"; do
      printf -- "- %s\n" "$blocker"
    done
  fi
  printf "\n- TSV: \`%s\`\n" "$TSV"
} >> "$REPORT" || exit 1

printf 'Soracloud readiness report: %s\n' "$REPORT"
printf 'Soracloud readiness TSV: %s\n' "$TSV"

if [ "$FAILED" -ne 0 ] || [ "$BLOCKED" -ne 0 ]; then
  exit 1
fi
